"""The provider keys our own scripts must keep, scrub or supply."""
from pathlib import Path
import re


def provider_keys():
    """Every ProviderId::api_key_env value, read from the Rust `providers!` table."""
    source = (Path(__file__).resolve().parents[3] / "crates/protocol/src/cloud_computers.rs").read_text()
    table = source[source.index("\nproviders! {\n"):]
    rows = table[:table.index("\n}\n")].splitlines()[2:]
    keys = re.findall(r'(?m)^ +\w+ "[a-z0-9-]+" "([A-Z0-9_]+)";$', "\n".join(rows))
    assert len(keys) == len(rows), rows
    assert "PRIZED_API_KEY" in keys and len(keys) == len(set(keys)) >= 5, keys
    return keys
