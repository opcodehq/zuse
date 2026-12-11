#!/usr/bin/env python3
"""Provider CLI wire adapter for the deterministic loopback model."""
import json
import os
from pathlib import Path
import sys
import subprocess
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def emit(frame_type, **fields):
    print(json.dumps({"type": frame_type, **fields}), flush=True)


def request(prompt, tool):
    authority = os.environ["ZUSE_LOCAL_DIRECTORY_ORIGIN"].rstrip("/")
    connection = (os.environ.get("ANTHROPIC_API_KEY") or os.environ.get("ANTHROPIC_AUTH_TOKEN")
                  or "account-login")
    if prompt == "Team Live probe secret precedence":
        marker = os.environ.get("TEAM_LIVE_SECRET_PROBE")
        scope = {"fixture-shared": "shared", "fixture-personal": "personal"}.get(marker, "absent")
        prompt += f" [{scope}]"
    payload = json.dumps({"prompt": prompt, "connection": connection, "tool": tool}).encode()
    try:
        with urlopen(Request(authority + "/fixture/model", payload,
                             {"Content-Type": "application/json"}), timeout=5) as response:
            return json.load(response)
    except HTTPError as error:
        if error.code != 429:
            raise
        return json.load(error)


def call_tool(tool, arguments):
    if "--mcp-config" not in sys.argv:
        return {"isError": True, "content": [{"type": "text", "text": "No MCP server configured"}]}
    config = json.loads(sys.argv[sys.argv.index("--mcp-config") + 1])
    _, name, method = tool.split("__", 2)
    server = config.get("mcpServers", {}).get(name)
    if not server or "command" not in server:
        return {"isError": True, "content": [{"type": "text", "text": "Unknown fixture MCP server"}]}
    frames = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-03-26", "capabilities": {},
                    "clientInfo": {"name": "Team Live", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
         "params": {"name": method, "arguments": arguments}},
    ]
    process = subprocess.Popen([server["command"], *server.get("args", [])],
                               env={**os.environ, **server.get("env", {})},
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    with process:
        try:
            for frame in frames:
                process.stdin.write(json.dumps(frame) + "\n")
                process.stdin.flush()
                if "id" not in frame:
                    continue
                while line := process.stdout.readline():
                    reply = json.loads(line)
                    if reply.get("id") == frame["id"]:
                        break
                else:
                    raise RuntimeError("MCP server closed without a result")
            return reply.get("result") or {"isError": True, "content": [
                {"type": "text", "text": json.dumps(reply.get("error", {}))}]}
        finally:
            process.terminate()


if "--version" in sys.argv:
    print("2.1.228")
    sys.exit(0)

for line in sys.stdin:
    frame = json.loads(line)
    if frame["type"] == "control_request":
        emit("control_response", response={"subtype": "success", "request_id": frame["request_id"],
             "response": {"models": [{"value": "claude-sonnet-4-6", "displayName": "Sonnet"}],
                          "commands": []}})
        continue
    if frame["type"] != "user":
        continue
    content = frame["message"]["content"]
    text = content if isinstance(content, str) else "\n".join(
        item.get("text", "") for item in content if item.get("type") == "text")
    tool = next((word for word in text.split() if word.startswith("mcp__")), None)
    answer = request(text, tool)
    if "resetsAt" in answer:
        emit("rate_limit_event", rate_limit_info={"status": "rejected", "rateLimitType": "five_hour",
                                                "resetsAt": answer["resetsAt"]})
        emit("result", subtype="error_during_execution", is_error=True, errors=["rate_limit"])
        break
    if answer["tool"]:
        _, _, raw = text.partition("live-tool-args=")
        arguments = json.JSONDecoder().raw_decode(raw.lstrip())[0] if raw.strip() else {}
        emit("assistant", message={"content": [{"type": "tool_use", "id": "team-live-tool",
                                                "name": answer["tool"], "input": arguments}]})
        result = call_tool(answer["tool"], arguments)
        emit("user", message={"content": [{"type": "tool_result", "tool_use_id": "team-live-tool",
                                           "content": result.get("content", []),
                                           "is_error": result.get("isError", False)}]})
    if text == "live-fork-push":
        push = subprocess.run([str(Path(__file__).resolve().with_name("git-fixture.sh")),
                               "push", "https://github.com/bruno/test.git",
                               "HEAD:refs/heads/team-live-round2"],
                              capture_output=True, text=True, timeout=30)
        answer["reply"] = f"Fixture fork push exited {push.returncode}."
    emit("stream_event", event={"type": "content_block_delta",
                                "delta": {"type": "text_delta", "text": answer["reply"]}})
    emit("result", subtype="success", is_error=False, result=answer["reply"],
         usage={"input_tokens": 1, "output_tokens": 1}, session_id="team-live-provider-session")
    break
