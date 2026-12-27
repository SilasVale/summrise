// scripts/operator-stop: the break-glass CLI against a local stub HTTP server (never the live hub).
//
// The CLI is the desktop/CLI half of hardening A1: `stop` POSTs /api/local/operator/stop, `resume`
// POSTs /api/local/operator/pause {scope:"all",paused:false}, and `status` GETs /api/local/operator.
// Every request carries the local Origin header and no bearer token. The stub pins the method, path,
// headers and JSON body; the failure tests pin the clear stderr errors and exit codes.
import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

const CLI = fileURLToPath(new URL("../../../scripts/operator-stop", import.meta.url));
const PYTHON = process.env.PYTHON || (process.platform === "win32" ? "python" : "python3");

function runCli(args) {
  return new Promise((resolve) => {
    const child = spawn(PYTHON, [CLI, ...args], { stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (bytes) => { stdout += bytes; });
    child.stderr.on("data", (bytes) => { stderr += bytes; });
    child.on("close", (code) => resolve({ code, stdout, stderr }));
  });
}

async function startStub(t, handler) {
  const requests = [];
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => { body += chunk; });
    req.on("end", () => {
      const entry = { method: req.method, url: req.url, headers: req.headers, body };
      requests.push(entry);
      handler(entry, res);
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => {
    server.closeAllConnections?.();
    return new Promise((resolve) => server.close(resolve));
  });
  return { port: server.address().port, requests };
}

function json(res, status, body) {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
}

test("stop, resume and status use the local operator routes with Origin and JSON bodies", async (t) => {
  const stub = await startStub(t, (req, res) => {
    if (req.method === "POST" && req.url === "/api/local/operator/stop") {
      return json(res, 200, { v: 1, ok: true, scope: "all", paused: true, changed: true, operator_paused: true, revision: 3, approvals_cancelled: 1, calls_cancelled: 2, at_ms: 10 });
    }
    if (req.method === "POST" && req.url === "/api/local/operator/pause") {
      return json(res, 200, { v: 1, ok: true, scope: "all", paused: false, changed: true, operator_paused: false, revision: 4, approvals_cancelled: 0, at_ms: 11 });
    }
    if (req.method === "GET" && req.url === "/api/local/operator") {
      return json(res, 200, { v: 1, operator_paused: false, control: { revision: 4, operator_paused: false, paused_tasks: [] }, pending_approvals: [], in_flight: [], tasks: [], policy_revision: 1, page_present: true, page_viewers: 1, at_ms: 12 });
    }
    return json(res, 404, { error: { code: "not_found", message: "no such route" } });
  });
  const origin = `http://127.0.0.1:${stub.port}`;

  const stop = await runCli(["stop", "--port", String(stub.port)]);
  assert.equal(stop.code, 0, stop.stderr);
  assert.match(stop.stdout, /AI work stopped — 2 calls cancelled, 1 approval cancelled/);
  assert.match(stop.stdout, /operator_paused=true/);
  const stopReq = stub.requests.find((r) => r.url === "/api/local/operator/stop");
  assert.equal(stopReq.method, "POST");
  assert.equal(stopReq.headers.origin, origin, "the local Origin header passes the same-origin gate");
  assert.equal(stopReq.headers["content-type"], "application/json");
  assert.equal(stopReq.headers.authorization, undefined, "no bearer token is sent");
  assert.equal(stopReq.body, "{}");

  const resume = await runCli(["resume", "--port", String(stub.port)]);
  assert.equal(resume.code, 0, resume.stderr);
  assert.match(resume.stdout, /AI work resumed/);
  const resumeReq = stub.requests.find((r) => r.url === "/api/local/operator/pause");
  assert.equal(resumeReq.method, "POST");
  assert.equal(resumeReq.headers.origin, origin);
  assert.equal(resumeReq.headers["content-type"], "application/json");
  assert.equal(resumeReq.headers.authorization, undefined);
  assert.equal(resumeReq.body, JSON.stringify({ scope: "all", paused: false }));

  const status = await runCli(["status", "--port", String(stub.port)]);
  assert.equal(status.code, 0, status.stderr);
  assert.match(status.stdout, /AI work is running/);
  assert.match(status.stdout, /operator_paused=false/);
  assert.match(status.stdout, /in_flight=0/);
  assert.match(status.stdout, /pending_approvals=0/);
  assert.match(status.stdout, /tasks=0/);
  assert.match(status.stdout, /revision=4/);
  const statusReq = stub.requests.find((r) => r.url === "/api/local/operator");
  assert.equal(statusReq.method, "GET");
  assert.equal(statusReq.headers.origin, origin);
});

test("--json prints the raw response and --reason is carried in the stop body", async (t) => {
  const stub = await startStub(t, (req, res) => {
    if (req.url === "/api/local/operator/stop") {
      return json(res, 200, { v: 1, ok: true, scope: "all", paused: true, changed: true, operator_paused: true, revision: 5, approvals_cancelled: 0, calls_cancelled: 0, at_ms: 13 });
    }
    return json(res, 404, { error: { code: "not_found", message: "no such route" } });
  });
  const result = await runCli(["stop", "--port", String(stub.port), "--reason", "drill", "--json"]);
  assert.equal(result.code, 0, result.stderr);
  const parsed = JSON.parse(result.stdout);
  assert.equal(parsed.ok, true);
  assert.equal(parsed.calls_cancelled, 0);
  assert.equal(stub.requests[0].body, JSON.stringify({ reason: "drill" }));
});

test("an HTTP error is a clear stderr error and exit 1", async (t) => {
  const stub = await startStub(t, (req, res) => json(res, 403, {
    error: { code: "origin_not_allowed", message: "the request did not come from this local origin" },
  }));
  const result = await runCli(["stop", "--port", String(stub.port)]);
  assert.equal(result.code, 1);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /^error: stop failed: HTTP 403 origin_not_allowed: the request did not come from this local origin/m);
});

test("--task pauses and resumes one task through the pause route", async (t) => {
  const stub = await startStub(t, (req, res) => {
    if (req.method === "POST" && req.url === "/api/local/operator/pause") {
      const body = JSON.parse(req.body);
      if (body.scope === "task" && body.task_id === "task-abc") {
        return json(res, 200, {
          v: 1, ok: true, scope: "task", task_id: "task-abc", paused: body.paused,
          changed: true, operator_paused: false, revision: 7, approvals_cancelled: 1, at_ms: 20,
        });
      }
    }
    return json(res, 404, { error: { code: "not_found", message: "no such route" } });
  });

  const stop = await runCli(["stop", "--task", "task-abc", "--port", String(stub.port), "--reason", "drill"]);
  assert.equal(stop.code, 0, stop.stderr);
  assert.match(stop.stdout, /AI task task-abc paused — 1 approval cancelled/);
  const stopReq = stub.requests.find((r) => r.url === "/api/local/operator/pause");
  assert.equal(stopReq.method, "POST");
  assert.equal(stopReq.body, JSON.stringify({ scope: "task", task_id: "task-abc", paused: true, reason: "drill" }));
  assert.equal(stopReq.headers.authorization, undefined);

  const resume = await runCli(["resume", "--task", "task-abc", "--port", String(stub.port)]);
  assert.equal(resume.code, 0, resume.stderr);
  assert.match(resume.stdout, /AI task task-abc resumed/);
  const resumeReq = stub.requests.filter((r) => r.url === "/api/local/operator/pause")[1];
  assert.equal(resumeReq.body, JSON.stringify({ scope: "task", task_id: "task-abc", paused: false }));
});

test("--task is refused with status", async () => {
  const result = await runCli(["status", "--task", "task-abc"]);
  assert.equal(result.code, 2);
  assert.match(result.stderr, /--task is only valid with stop or resume/);
});

test("an unreachable API is a clear stderr error and exit 2", async () => {
  const server = createServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = server.address().port;
  await new Promise((resolve) => server.close(resolve));
  // Windows retries a refused loopback connect for ~2 s, so a 2 s timeout raced the refusal
  // into the timeout branch; allow the refusal to arrive so this pins the unreachable message.
  const result = await runCli(["stop", "--port", String(port), "--timeout", "10"]);
  assert.equal(result.code, 2);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /cannot reach the local Summrise API at http:\/\/127\.0\.0\.1:\d+/);
  assert.match(result.stderr, /Is the device running on port \d+\?/);
});

test("a hanging API times out with a clear stderr error and exit 2", async (t) => {
  const stub = await startStub(t, () => { /* never answer */ });
  const result = await runCli(["status", "--port", String(stub.port), "--timeout", "0.5"]);
  assert.equal(result.code, 2);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /did not answer within 0\.5 s/);
});

test("usage errors exit 2 and --help exits 0", async () => {
  const help = await runCli(["--help"]);
  assert.equal(help.code, 0);
  assert.match(help.stdout, /Stop, resume or inspect/);
  const bad = await runCli(["bogus"]);
  assert.equal(bad.code, 2);
  assert.match(bad.stderr, /invalid choice/);
});
