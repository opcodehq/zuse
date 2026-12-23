"""`scripts/trace.py`: every log shape in use parses, nothing secret or
personal gets through, and the reads it builds are safe to run on a live
database. See internal-docs/reliability/untraceable-failures.md."""

import argparse
import contextlib
import datetime as dt
import importlib.util
import io
import json
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("zuse_trace", ROOT / "scripts/trace.py")
trace = importlib.util.module_from_spec(spec)
spec.loader.exec_module(trace)

UTC = dt.timezone.utc
WS = "workspace_c0d2ac8a9b5d4572acfa2808905a08e1"
# A server container line exactly as `docker logs -t` prints it today.
DOCKER = ("2026-12-23T11:06:51.032823460Z \x1b[2m2026-12-23T11:06:51.032389Z\x1b[0m \x1b[32m INFO\x1b[0m "
          "\x1b[1mcloud_runtime_request\x1b[0m\x1b[1m{\x1b[0m\x1b[3mworkspace\x1b[0m\x1b[2m=\x1b[0m" + WS +
          " \x1b[3moperation\x1b[0m\x1b[2m=\x1b[0m\"transcript_upload\"\x1b[1m}\x1b[0m\x1b[2m:\x1b[0m "
          "\x1b[2mzuse_cloud::runtime::transcript\x1b[0m\x1b[2m:\x1b[0m Cloud object publication phase "
          "\x1b[3mphase\x1b[0m\x1b[2m=\x1b[0m\"transcript-object-put\" \x1b[3mduration_ms\x1b[0m\x1b[2m=\x1b[0m739")
REFUSED = ("2026-12-23T11:07:41.834473795Z 2026-12-23T11:07:41.834308Z  INFO zuse_cloud::routes::refusal_log: "
           "Cloud workspace request refused status=404 code=\"cloud_task_command_not_found\" workspace=" + WS +
           " route=/v1/cloud/workspaces/{id}/task-commands/queue")
DESKTOP = ("2026-12-23T11:07:40.100000Z  WARN zuse_engine::cloud::failure_log: cloud request refused "
           "method=POST route=\"/v1/cloud/workspaces/{id}/task-commands\" status=409 code=\"cloud_task_steer_selection_changed\" repeats=1")


def at(text):
    return trace.parse_timestamp(text)


class Lines(unittest.TestCase):
    def test_server_line_with_colour_span_and_docker_time(self):
        entry = trace.parse_line(DOCKER, "api")
        self.assertEqual(entry.at, at("2026-12-23T11:06:51.032389Z"))
        self.assertEqual((entry.level, entry.target), ("INFO", "zuse_cloud::runtime::transcript"))
        self.assertEqual(entry.message, "Cloud object publication phase")
        self.assertEqual(entry.fields["workspace"], WS)
        self.assertEqual(entry.fields["operation"], '"transcript_upload"')
        self.assertEqual(entry.fields["duration_ms"], "739")

    def test_refusal_carries_its_code(self):
        entry = trace.parse_line(REFUSED, "api")
        self.assertEqual(entry.code(), "cloud_task_command_not_found")
        self.assertEqual(entry.fields["route"], "/v1/cloud/workspaces/{id}/task-commands/queue")
        self.assertTrue(trace.is_problem(entry))

    def test_desktop_line_without_docker_time(self):
        entry = trace.parse_line(DESKTOP, "desktop")
        self.assertEqual((entry.level, entry.message), ("WARN", "cloud request refused"))
        self.assertEqual(entry.code(), "cloud_task_steer_selection_changed")

    def test_span_without_fields_is_not_taken_for_the_target(self):
        entry = trace.parse_line("2026-12-23T11:00:00.000000Z  INFO request: zuse_cloud::gateway: Gateway socket closed role=\"client\"", "api")
        self.assertEqual((entry.target, entry.message), ("zuse_cloud::gateway", "Gateway socket closed"))

    def test_message_with_no_target(self):
        entry = trace.parse_line("2026-12-23T11:00:00.000000Z ERROR application panic", "desktop")
        self.assertEqual((entry.level, entry.target, entry.message), ("ERROR", "", "application panic"))

    def test_json_line_of_the_logging_library(self):
        line = json.dumps({"timestamp": "2026-12-23T11:00:01.5Z", "level": "WARN", "target": "zuse_cloud::x",
                           "fields": {"message": "wake failed", "code": "wake_failed", "attempt": 2},
                           "spans": [{"name": "request", "workspace": WS}]})
        entry = trace.parse_line("2026-12-23T11:00:01.600000000Z " + line, "worker")
        self.assertEqual((entry.at, entry.level, entry.message), (at("2026-12-23T11:00:01.5Z"), "WARN", "wake failed"))
        self.assertEqual((entry.fields["workspace"], entry.fields["attempt"], entry.code()), (WS, "2", "wake_failed"))

    def test_supervisor_line_has_no_time_and_takes_the_one_above(self):
        above = at("2026-12-23T11:00:00Z")
        entry = trace.parse_line('{"event":"runtime_relaunched","childPid":41,"attempt":1}', "runtime", fallback=above)
        self.assertEqual((entry.at, entry.message, entry.fields["attempt"]), (above, "runtime_relaunched", "1"))
        self.assertIsNone(trace.parse_line('{"event":"runtime_relaunched"}', "runtime"))

    def test_timestamps(self):
        self.assertEqual(at("2026-12-23T11:06:51.032823460Z"), dt.datetime(2026, 12, 23, 11, 6, 51, 32823, UTC))
        self.assertEqual(at("2026-12-23T12:06:51+01:00"), dt.datetime(2026, 12, 23, 11, 6, 51, tzinfo=UTC))
        now = dt.datetime(2026, 12, 23, 15, 0, tzinfo=UTC)
        self.assertEqual(trace.parse_time("11:05", now), dt.datetime(2026, 12, 23, 11, 5, tzinfo=UTC))
        self.assertEqual(trace.parse_time("2026-12-22 23:10", now), dt.datetime(2026, 12, 22, 23, 10, tzinfo=UTC))
        self.assertEqual(trace.parse_duration("90s"), dt.timedelta(seconds=90))
        self.assertEqual(trace.from_millis(1797843229842).year, 2026)
        with self.assertRaises(ValueError):
            trace.parse_duration("soon")


class Reading(unittest.TestCase):
    SINCE, UNTIL = at("2026-12-23T11:00:00Z"), at("2026-12-23T11:10:00Z")

    def test_only_lines_naming_the_id_inside_the_window(self):
        other = REFUSED.replace(WS, "workspace_someone_else")
        late = REFUSED.replace("T11:07:41", "T11:17:41")
        found = trace.read_entries([DOCKER, other, late, REFUSED], "api", self.SINCE, self.UNTIL, {WS}, floor=None)
        self.assertEqual([e.message for e in found], ["Cloud object publication phase", "Cloud workspace request refused"])

    def test_a_persons_own_file_also_gives_its_warnings(self):
        quiet = DESKTOP.replace(" WARN", " INFO").replace("refused", "sent")
        found = trace.read_entries([DESKTOP, quiet], "desktop", self.SINCE, self.UNTIL, {WS}, floor="WARN")
        self.assertEqual([(e.message, e.loose) for e in found], [("cloud request refused", True)])

    def test_a_backtrace_line_stays_with_its_panic(self):
        lines = ["2026-12-23T11:05:00.000000Z ERROR zuse: application panic workspace=" + WS, "   3: zuse_engine::submit workspace=" + WS]
        found = trace.read_entries(lines, "desktop", self.SINCE, self.UNTIL, {WS}, floor="WARN")
        self.assertEqual([e.at for e in found], [at("2026-12-23T11:05:00Z")] * 2)

    def test_repeats_collapse_only_for_the_same_subject(self):
        first = trace.parse_line(DOCKER, "api")
        again = trace.parse_line(DOCKER.replace("51.032389", "52.032389"), "api")
        elsewhere = trace.parse_line(DOCKER.replace(WS, "workspace_other"), "api")
        shown = trace.collapse([first, again, elsewhere])
        self.assertEqual([len(rest) for _, rest in shown], [1, 0])

    def test_problems_and_silences(self):
        entries = [trace.parse_line(DOCKER, "api"), trace.parse_line(REFUSED, "api")]
        self.assertEqual([what for (what, _), _ in trace.problems(entries)], ["cloud_task_command_not_found"])
        self.assertEqual(len(trace.gaps(entries, dt.timedelta(seconds=30))), 1)
        self.assertEqual(trace.gaps(entries, dt.timedelta(seconds=300)), [])


class Redaction(unittest.TestCase):
    """What the pattern redactor must remove and must keep. The same cases
    are run through the diagnostics bundle (crates/message-trace/src/bundle.rs),
    which keeps listed fields only and so must hold none of them."""

    CASES = json.loads((ROOT / "scripts/fixtures/trace-redaction.json").read_text())

    def test_secrets_and_content_are_removed(self):
        self.assertGreaterEqual(len(self.CASES["removed"]), 30)
        for case in self.CASES["removed"]:
            cleaned = trace.redact(case["line"])
            for piece in case["forbidden"]:
                self.assertNotIn(piece, cleaned, case["name"])

    def test_ids_codes_and_digests_survive(self):
        for line in self.CASES["kept"]:
            self.assertEqual(trace.redact(line), line)

    def test_redacting_twice_changes_nothing_more(self):
        for case in self.CASES["removed"]:
            once = trace.redact(case["line"])
            self.assertEqual(trace.redact(once), once, case["name"])

    def test_a_traced_id_survives_even_when_it_looks_opaque(self):
        odd = "Zm9vYmFyYmF6cXV4Zm9vYmFyYmF6cXV4Zm9vYmFyYmF6cXV4"
        self.assertNotIn(odd, trace.redact(f"saw {odd}"))
        trace.KEEP.add(odd)
        try:
            self.assertIn(odd, trace.redact(f"saw {odd}"))
        finally:
            trace.KEEP.clear()

    def test_printed_lines_are_redacted(self):
        entry = trace.parse_line(DESKTOP.replace("repeats=1", 'repeats=1 token="abc123secretvalue"'), "desktop")
        self.assertNotIn("abc123secretvalue", trace.show(entry, day=False))


class References(unittest.TestCase):
    def test_shared_vectors(self):
        vectors = json.loads((ROOT / "crates/message-trace/fixtures/references.json").read_text())
        self.assertGreaterEqual(len(vectors), 5)
        for item in vectors:
            self.assertEqual(trace.ref_of(item["messageId"]), item["ref"])

    def test_a_reference_reads_back_whatever_the_typing(self):
        ref = trace.ref_of("m-1")
        self.assertEqual(len(ref), 8)
        self.assertEqual(trace.ref_of_hex(trace.ref_hex(ref)), ref)
        self.assertEqual(trace.ref_hex(ref.lower()), trace.ref_hex(ref))
        self.assertEqual(trace.ref_hex("OIL00000"), trace.ref_hex("01100000"))
        self.assertIsNone(trace.ref_hex("short"))
        self.assertIsNone(trace.ref_hex("UUUUUUUU"))


class Reads(unittest.TestCase):
    SINCE, UNTIL = at("2026-12-23T11:00:00Z"), at("2026-12-23T11:10:00Z")

    def ids(self, **given):
        return {key: set(given.get(key, ())) for key in ("workspace", "session", "command", "message")}

    def all_sql(self, ids, hex_ref=None):
        statements = trace.record_queries(ids, self.SINCE, self.UNTIL, hex_ref, True) + trace.related_queries(ids, self.SINCE, self.UNTIL)
        return statements

    def test_never_reads_content_columns(self):
        for _, sql in self.all_sql(self.ids(workspace=[WS], command=["c1"], message=["m1"], session=["s1"])):
            for column in ("envelope ", "envelope,", "ciphertext", "actor", "result_iv", "lease_token", "metadata", "details", "SELECT *"):
                self.assertNotIn(column, sql)
            self.assertIn("LIMIT", sql)
            self.assertTrue(sql.lstrip().upper().startswith("SELECT"))

    def test_an_id_that_could_break_out_of_the_query_is_refused(self):
        for bad in ("x' OR '1'='1", "a;DROP TABLE x", "a b", "", "x\\", "a\"b", "$(id)"):
            with self.assertRaises(ValueError):
                trace.record_queries(self.ids(workspace=[bad]), self.SINCE, self.UNTIL, None, False)
            with self.assertRaises(ValueError):
                trace.related_queries(self.ids(command=[bad]), self.SINCE, self.UNTIL)

    def test_a_workspace_alone_is_bounded_by_the_window(self):
        sql = dict(trace.record_queries(self.ids(workspace=[WS]), self.SINCE, self.UNTIL, None, True))
        low = str(int(self.SINCE.timestamp() * 1000))
        for label in ("execution", "queue", "event"):
            self.assertIn(low, sql[label])

    def test_a_reference_finds_its_message_without_the_timeline_table(self):
        sql = dict(trace.record_queries(self.ids(), self.SINCE, self.UNTIL, trace.ref_hex(trace.ref_of("m-1")), False))
        self.assertIn("sha256(convert_to(message_id,'UTF8'))", sql["execution"])
        self.assertNotIn("event", sql)

    def test_the_whole_read_is_one_read_only_transaction(self):
        sent = {}

        class Fake(trace.Server):
            def run(self, script, stdin=None, timeout=120):
                sent["script"], sent["sql"] = script, stdin
                return 0, 'noise\nJ|a|{"n":1}\nJ|a|{"n":2}\n(2 rows)\n', ""

        rows = Fake("staging", "host", None, "/root/sq.sh").query([("a", "SELECT 1 AS n")])
        self.assertEqual(rows, {"a": [{"n": 1}, {"n": 2}]})
        self.assertTrue(sent["sql"].startswith("BEGIN READ ONLY;"))
        self.assertTrue(sent["sql"].rstrip().endswith("ROLLBACK;"))
        self.assertIn('rm -f "$f"', sent["script"])
        self.assertIn("f=$(mktemp) &&", sent["script"])

    def test_a_database_error_is_reported_without_its_connection_string(self):
        class Fake(trace.Server):
            def run(self, script, stdin=None, timeout=120):
                return 1, "psql: ERROR: could not connect to postgresql://u:pw123456@h/db\n", ""

        with self.assertRaises(RuntimeError) as raised:
            Fake("staging", "host", None, "/root/sq.sh").query([("a", "SELECT 1")])
        self.assertNotIn("pw123456", str(raised.exception))

    def test_a_host_that_does_not_answer_is_reported_without_the_command(self):
        with self.assertRaises(RuntimeError) as raised:
            trace.Server("staging", "local", None, None).run("sleep 5; echo secret-in-command", timeout=0.2)
        self.assertEqual(str(raised.exception), "the host did not answer within 0.2 s")

    def test_there_is_no_option_that_runs_a_command_of_the_callers(self):
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            trace.parser().parse_args(["--runtime-cmd", "id"])
        self.assertNotIn("shell=True", (ROOT / "scripts/trace.py").read_text())

    def test_container_reads_only_name_this_environment_and_quote_every_id(self):
        sent = {}

        class Fake(trace.Server):
            def run(self, script, stdin=None, timeout=120):
                sent["script"] = script
                return 0, "@@container api\n" + REFUSED + "\n@@container worker\n", ""

        found = Fake("staging", "host", None, None).logs(self.SINCE, self.UNTIL, {WS, "queue:abc"}, None, 100)
        self.assertEqual((len(found["api"]), found["worker"]), (1, []))
        self.assertNotIn("production", sent["script"])
        self.assertEqual(sent["script"].count("docker logs -t"), len(trace.CONTAINERS))
        self.assertEqual(sent["script"].count("journalctl CONTAINER_NAME=$n --since '2026-12-23 11:00:00 UTC'"), len(trace.CONTAINERS))
        self.assertEqual(sent["script"].count("docker inspect -f"), len(trace.CONTAINERS))
        for word in ("docker rm", "docker exec", "docker restart", "docker run", ">", "sudo"):
            self.assertNotIn(word, sent["script"].replace("2>&1", "").replace("2>/dev/null", ""))


class Source(unittest.TestCase):
    """Which log a container is read from is decided once, by how the
    container logs now. After a rollback from the host journal to json-file
    the journal still holds old lines; they must not hide the current ones."""

    def read(self, driver):
        import os
        import stat
        import tempfile
        with tempfile.TemporaryDirectory() as folder:
            stubs = {
                "docker": '#!/bin/sh\nif [ "$1" = inspect ]; then echo "%s"; else echo "2026-12-23T11:05:00.000000000Z 2026-12-23T11:05:00.000000Z  INFO zuse: from-docker workspace=%s"; fi\n' % (driver, WS),
                "journalctl": '#!/bin/sh\necho "2026-12-23T11:04:00.000000Z  INFO zuse: from-journal workspace=%s"\n' % WS,
            }
            for name, body in stubs.items():
                path = pathlib.Path(folder) / name
                path.write_text(body)
                path.chmod(path.stat().st_mode | stat.S_IEXEC)
            before = os.environ["PATH"]
            os.environ["PATH"] = folder + os.pathsep + before
            try:
                found = trace.Server("staging", "local", None, None).logs(at("2026-12-23T11:00:00Z"), at("2026-12-23T11:10:00Z"), {WS}, None, 100)
            finally:
                os.environ["PATH"] = before
        return sorted({line.split("zuse: ")[1].split()[0] for lines in found.values() for line in lines})

    def test_a_container_on_json_file_is_read_from_docker_even_when_the_journal_has_old_lines(self):
        self.assertEqual(self.read("json-file"), ["from-docker"])

    def test_a_container_on_the_journal_is_read_from_the_journal(self):
        self.assertEqual(self.read("journald"), ["from-journal"])


class Stored(unittest.TestCase):
    def test_records_become_entries_and_widen_the_search(self):
        rows = {
            "execution": [{"workspace_id": WS, "session_id": "s1", "command_id": "c1", "message_id": "m1", "state": "failed",
                           "error_code": "runtime-process-lost", "turn_id": None, "runtime_generation": 2,
                           "created_at": 1797843229842, "updated_at": 1797843239842, "usage_started_at": None}],
            "queue": [{"workspace_id": WS, "session_id": "s1", "queue_id": "q1", "message_id": "m1", "state": "claimed", "position": 3,
                       "hold_for_turn_end": False, "claimed_command_id": "c1", "created_at": 1797843229000, "updated_at": 1797843229842}],
            "event": [{"workspace_id": WS, "session_id": "s1", "message_id": "m1", "ref": trace.ref_of("m1"), "at": 1797843229900,
                       "source": "runtime", "event": "claimed", "code": None, "attempt": 1, "command_id": "c1", "duration_ms": 12,
                       "detail": {"bytes": 52948}}],
        }
        ids = {key: set() for key in ("workspace", "session", "command", "message")}
        trace.widen(ids, rows)
        self.assertEqual(ids, {"workspace": {WS}, "session": {"s1"}, "command": {"c1"}, "message": {"m1"}})
        entries = sorted(trace.record_entries(rows), key=lambda e: e.at)
        self.assertEqual(entries[-1].message, "execution record now failed")
        self.assertEqual((entries[-1].level, entries[-1].code()), ("WARN", "runtime-process-lost"))
        claimed = next(e for e in entries if e.component == "timeline:runtime")
        self.assertEqual((claimed.message, claimed.fields["detail.bytes"]), ("claimed", "52948"))


class EndToEnd(unittest.TestCase):
    def test_files_only_trace_prints_a_merged_redacted_timeline(self):
        import tempfile
        with tempfile.TemporaryDirectory() as folder:
            desktop = pathlib.Path(folder) / "zuse-headed.log"
            runtime = pathlib.Path(folder) / "rust-runtime.log"
            desktop.write_text(DESKTOP.replace("repeats=1", "repeats=1 workspace=" + WS + ' token="abc123secretvalue"') + "\n")
            runtime.write_text("2026-12-23T11:07:39.000000Z  INFO zuse_cloud_runtime::mailbox: Command leased workspace=" + WS + " command=c1\n"
                               '{"event":"runtime_relaunched","attempt":1,"workspace":"' + WS + '"}\n')
            args = trace.parser().parse_args(["--workspace", WS, "--from", "2026-12-23T11:00:00Z", "--to", "2026-12-23T11:10:00Z",
                                              "--desktop-log", str(desktop), "--runtime-log", str(runtime)])
            out = io.StringIO()
            self.assertEqual(trace.trace(args, out), 0)
            text = out.getvalue()
        lines = [line for line in text.splitlines() if line[:2].isdigit()]
        self.assertEqual([line.split()[1] for line in lines], ["runtime", "runtime", "desktop"])
        self.assertIn("cloud_task_steer_selection_changed", text)
        self.assertNotIn("abc123secretvalue", text)

    def test_production_has_no_default_database_reader(self):
        args = argparse.Namespace(env="production", host="h", ssh_key=None, sql_helper=None, no_db=False)
        self.assertIsNone(trace.server_of(args).helper)
        args.env = "staging"
        self.assertEqual(trace.server_of(args).helper, "/root/sq.sh")


if __name__ == "__main__":
    unittest.main()
