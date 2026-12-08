#!/usr/bin/env python3
"""Bootstrap disposable databases using the repository's migration runner."""
import argparse
import importlib.util
import os
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[3]
PG = ["-h", "127.0.0.1", "-p", "55439", "-U", "zuse_test"]
SCHEMA = "zuse_team_live"
DATABASE = os.environ.get("ZUSE_TEAM_LIVE_DATABASE", SCHEMA)


def check_name(name):
    if not re.fullmatch(r"zuse_team_live(?:_[a-z0-9]+)*", name):
        raise ValueError("Expected an isolated team acceptance database name")


def database_url(name):
    check_name(name)
    return f"postgresql://zuse_test@127.0.0.1:55439/{name}?sslmode=disable"


def create_database(name):
    check_name(name)
    present = subprocess.check_output(
        ["psql", *PG, "-XAt", "-d", "postgres", "-c",
         f"SELECT 1 FROM pg_database WHERE datname='{name}'"], text=True)
    if present.strip() != "1":
        subprocess.run(["createdb", *PG, name], check=True)


def migrate(root, name, workspace):
    spec = importlib.util.spec_from_file_location("cloud_database", root / "infra/cloud/database.py")
    runner = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(runner)
    # Reuse the migration ledger and SQL unchanged with a local schema identity.
    runner.SCHEMAS["local"] = SCHEMA
    url = database_url(name)
    print(runner.execute(url, runner.render("local")))
    additional = ("0074_workspace_automations.sql",) if workspace else ()
    if workspace:
        print(runner.execute(url, runner.render_brokeboy("local", additional)))
    else:
        print(runner.execute(url, runner.render_brokeboy("local")))


def dump(name):
    sql = subprocess.check_output(
        ["pg_dump", *PG, "-s", "-O", "-x", "-n", SCHEMA, name], text=True)
    return re.sub(r"(?m)^\\(?:un)?restrict .*\n", "", sql)


def compare(fresh_database):
    revision = subprocess.check_output(
        ["git", "rev-parse", "--short", "origin/main"], cwd=ROOT, text=True,
    ).strip()
    main = ROOT / f".context/team-live-main-{revision}"
    if not main.exists():
        subprocess.run(["git", "worktree", "add", "--detach", str(main), "origin/main"],
                       cwd=ROOT, check=True)
    upgrade = f"{fresh_database}_upgrade"
    create_database(upgrade)
    ledger = subprocess.check_output(
        ["psql", *PG, "-XAt", "-d", upgrade, "-c",
         f"SELECT to_regclass('{SCHEMA}.zuse_cloud_schema_migrations')"], text=True)
    if not ledger.strip():
        migrate(main, upgrade, False)
    migrate(ROOT, upgrade, True)
    fresh = dump(fresh_database)
    upgraded = dump(upgrade)
    out = Path(os.environ.get("ZUSE_TEAM_LIVE_STATE", ROOT / ".context/live-test-1208"))
    out.mkdir(parents=True, exist_ok=True)
    (out / "fresh-schema.sql").write_text(fresh)
    (out / "upgraded-schema.sql").write_text(upgraded)
    subprocess.run(["diff", "-u", str(out / "fresh-schema.sql"),
                    str(out / "upgraded-schema.sql")], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--compare", action="store_true")
    args = parser.parse_args()
    create_database(DATABASE)
    migrate(ROOT, DATABASE, True)
    if args.compare:
        compare(DATABASE)
