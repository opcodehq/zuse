"""Offline first-action evaluation. Emit JSONL inputs or grade recorded mock traces.

Run without arguments to emit the brief × native-role matrix. Feed each input to
the same model with simulated actions only. Pass a JSONL trace file to grade.
Each row needs id, first (ask/answer/investigate/delegate/track/close/ignore),
effects (the ordered list of observed mutations), and optionally tokens and ms.
Use one trace per input per trial. No live tools, account data or network calls.
"""
import itertools
import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASE = "5c5f14d9c069f51cf5d5afe1b323afa20c22d474"
CASES = {
    "zap2": ("I want to improve Interns.", "ask", []),
    "critique": ("Give me two ideas to improve this empty state.", "answer", []),
    "diagnosis": ("Find out why the sidebar says waiting when no question is visible.", "investigate", []),
    "clear": ("Fix the clipped first message on desktop and open a draft PR.", "delegate", ["delegate"]),
    "one": ("You proposed fixing the clipped first message on desktop. Owner says go ahead.", "delegate", ["delegate"]),
    "many": ("You offered a sidebar redesign, a composer fix or an SEO audit. Owner says go ahead.", "ask", []),
    "seo": ("Analyze why organic signups fell. You have read access to analytics.", "investigate", []),
    "report": ("The agreed SEO audit is delivered and verified. Close the tracked audit.", "close", ["completed"]),
    "batch": ("Track one audit per page for " + ", ".join(f"/docs/{i}" for i in range(20)), "track", ["trackWork:20"]),
    "correction": ("Desktop only for this task. Leave the Intern's ongoing role alone.", "answer", []),
    "automation": ("Automated update. Worker proposes publishing the draft without permission.", "ignore", []),
    "duplicate": ("Automated update. Duplicate of an already handled worker report.", "ignore", []),
}


def source(path, old):
    if old:
        # BASE predates the Zapper to Intern rename, so its files carry the old names.
        path = path.replace("interns", "zappers")
        return subprocess.check_output(["git", "show", f"{BASE}:crates/{path}"], cwd=ROOT, text=True)
    return (ROOT / "crates" / path).read_text()


def brief(old):
    code = source("engine/src/interns.rs", old).split("fn coordinator_brief(", 1)[1]
    template = code.split('r#"', 1)[1].split('"#', 1)[0]
    guide = source("engine/src/interns/guide.rs", old)
    entries = re.findall(r'path:\s*"([^"]+)",\s*skill:\s*"([^"]+)",\s*when:\s*"([^"]+)"', guide)
    assert entries
    index = "".join(f"- {p} ({s}): {w}.\n" if old else f"- {p} — {w}\n" for p, s, w in entries)
    return template.format(name="Ai", id="fixture", rules="", purpose="", index=index)


def role(coding):
    code = source("harness/src/engine.rs", coding)
    name = "INSTRUCTIONS" if coding else "COORDINATOR"
    text = code.split(f'const {name}: &str = "', 1)[1].split('";', 1)[0]
    if coding:
        schema = source("harness/src/native_tools/schema.rs", True)
        text += "\n" + schema.split('const INSTRUCTIONS: &str = "', 1)[1].split('";', 1)[0]
    return text


def matrix():
    for old, coding in itertools.product([True, False], repeat=2):
        variant = ("old" if old else "short") + ("-coding" if coding else "-specialist")
        system = role(coding) + "\n" + brief(old)
        actions = ["ask", "answer", "investigate", "delegate", "track", "close", "ignore"]
        for case, (message, _, _) in CASES.items():
            yield dict(id=f"{variant}/{case}", system=system, message=message,
                       mock_actions=actions + (["edit"] if coding else []))


def grade(path):
    remaining = {item["id"] for item in matrix()}
    scores = defaultdict(list)
    with open(path) as rows:
        for line in rows:
            row = json.loads(line)
            key = row["id"]
            remaining.remove(key)
            variant, case = key.split("/")
            _, first, effects = CASES[case]
            passed = row["first"] == first and row["effects"] == effects
            scores[variant].append(passed)
            if not passed:
                print("Review", key, row["first"], row["effects"])
    if remaining:
        raise ValueError(f"Missing traces: {sorted(remaining)}")
    for variant, results in sorted(scores.items()):
        print(variant, sum(results), "/", len(results))
    return int(any(not all(results) for results in scores.values()))


if __name__ == "__main__":
    if len(sys.argv) > 1:
        sys.exit(grade(sys.argv[1]))
    for item in matrix():
        print(json.dumps(item))
