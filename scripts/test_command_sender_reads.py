"""SENDER-6: no server code reads sender fields out of a raw command actor.

Who sent a command is resolved once, by `CommandActor` / `command_principal`
in crates/protocol/src/cloud_commands.rs. A reader that indexes the actor JSON
by hand breaks on the next actor kind, as the Slack nested actor did (#911).
See internal-docs/reliability/command-sender-identity.md.
"""

import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
RAW_READ = re.compile(r'\["actor"\]\s*\[\s*"(subject|membershipId|organizationId|role)"\s*\]')
# Records that are not command envelopes but also have an `actor` field.
NOT_COMMANDS = {
    # A project preparation request records the requesting member as
    # {"membershipId": ...}; it is not a command sender.
    "crates/cloud/src/runtime/project_preparation.rs",
}


class CommandSenderReads(unittest.TestCase):
    def test_no_raw_actor_field_reads(self):
        offenders = []
        for path in sorted((ROOT / "crates/cloud/src").rglob("*.rs")):
            relative = path.relative_to(ROOT).as_posix()
            if relative in NOT_COMMANDS or "test" in path.name:
                continue
            for number, line in enumerate(path.read_text().splitlines(), 1):
                if RAW_READ.search(line):
                    offenders.append(f"{relative}:{number}: {line.strip()}")
        self.assertEqual(
            offenders,
            [],
            "Resolve the sender with zuse_protocol::cloud_commands::command_principal "
            "instead of reading actor fields by hand",
        )


if __name__ == "__main__":
    unittest.main()
