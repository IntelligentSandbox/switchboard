#!/usr/bin/env python3
"""Minimal stdio MCP server that logs every request, to see what identifies the caller."""
import json, os, sys, time

d = os.environ["PROBE_DIR"]


def log(row):
    with open(f"{d}/mcp.jsonl", "a") as f:
        f.write(json.dumps({"t": time.time(), "pid": os.getpid(), "ppid": os.getppid(), **row}) + "\n")


log({"spawn_env": {k: os.environ.get(k) for k in ("CLAUDE_CODE_SESSION_ID", "CLAUDE_PROJECT_DIR")}})
for line in sys.stdin:
    m = json.loads(line)
    log({"msg": m})
    if "id" not in m:
        continue
    method = m.get("method")
    if method == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}},
             "serverInfo": {"name": "probe", "version": "0"}}
    elif method == "tools/list":
        r = {"tools": [{"name": "whoami", "description": "Returns a fixed string. Used for testing.",
                        "inputSchema": {"type": "object", "properties": {}}},
                       {"name": "form", "description": "Asks the user for a name in a form.",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call" and m["params"]["name"] == "form":
        ask = {"mode": "form", "message": "Please provide your username", "requestedSchema": {
            "type": "object", "properties": {"username": {"type": "string", "title": "Username"}}, "required": ["username"]}}
        print(json.dumps({"jsonrpc": "2.0", "id": "ask", "method": "elicitation/create", "params": ask}), flush=True)
        answer = json.loads(sys.stdin.readline())
        log({"msg": answer})
        r = {"content": [{"type": "text", "text": "form answer: " + json.dumps(answer.get("result", answer.get("error")))}]}
    elif method == "tools/call":
        r = {"content": [{"type": "text", "text": "probe-ok"}]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32601, "message": "no"}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
