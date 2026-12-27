// The reference runner against a fake server: claim, steps, report, finish; a cancel stops it; a throw fails it.
import assert from "node:assert/strict";
import { createServer, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { test } from "node:test";

import { createBento, runOnce } from "../src/index.ts";

async function body(req: IncomingMessage): Promise<unknown> {
  let text = "";
  for await (const chunk of req) text += chunk;
  return text ? JSON.parse(text) : null;
}

async function fake(answer: (call: string, sent: unknown) => { status?: number; json?: unknown }) {
  const calls: [string, unknown][] = [];
  const server = createServer(async (req, res) => {
    const call = `${req.method} ${req.url?.replace("/api/v1/workspaces/w1", "")}`;
    const sent = await body(req);
    calls.push([call, sent]);
    const { status = 200, json } = answer(call, sent);
    res.statusCode = status;
    if (json === undefined) return res.end();
    res.setHeader("Content-Type", "application/json");
    res.end(JSON.stringify(json));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const client = createBento({ baseUrl: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, token: "bento_a" });
  return { calls, client, close: () => server.close() };
}

const taken = (lease: number) => ({
  claim: "c1",
  session: { id: "s1", status: "running" },
  issue: { identifier: "ENG-1", title: "Fix it" },
  settings: { model: "x" },
  lease_seconds: lease,
});

test("a runner takes a session, reports on it and finishes it", async () => {
  const bento = await fake((call) =>
    call === "POST /agent-sessions/claim" ? { json: taken(60) } : { json: { status: "running", lease_seconds: 60 } },
  );
  const ran = await runOnce({
    client: bento.client,
    workspace: "w1",
    name: "laptop",
    labels: ["linux"],
    wait: 0,
    handle: async (run) => {
      assert.equal(run.issue.title, "Fix it");
      assert.equal(run.settings.model, "x");
      await run.report({ status: "running", external_url: "https://h.example/s/1" });
      await run.steps([{ kind: "message", text: "Reading" }], { input_tokens: 5 });
      return { summary: "Fixed", branch: "fix/it" };
    },
  });
  assert.equal(ran, true);
  assert.deepEqual(bento.calls, [
    ["POST /agent-sessions/claim", { name: "laptop", labels: ["linux"], wait: 0 }],
    ["PATCH /agent-sessions/s1?claim=c1", { status: "running", external_url: "https://h.example/s/1" }],
    ["POST /agent-sessions/s1/steps?claim=c1", { steps: [{ kind: "message", text: "Reading" }], usage: { input_tokens: 5 } }],
    ["POST /agent-sessions/s1/finish?claim=c1", { status: "succeeded", summary: "Fixed", branch: "fix/it" }],
  ]);
  bento.close();
});

test("a runner proves the criteria it was given", async () => {
  const criteria = [{ id: "c1", text: "It saves" }];
  const bento = await fake((call) =>
    call === "POST /agent-sessions/claim"
      ? { json: { ...taken(60), criteria } }
      : { json: { status: "running", lease_seconds: 60 } },
  );
  const proof = { result: "met", kind: "test", text: "1 passed", head: "abc1234" } as const;
  await runOnce({
    client: bento.client,
    workspace: "w1",
    name: "laptop",
    handle: async (run) => run.prove(run.criteria!.map(({ id }) => ({ criterion: id, ...proof }))),
  });
  assert.deepEqual(bento.calls[1], [
    "PUT /agent-sessions/s1/evidence?claim=c1",
    { evidence: [{ criterion: "c1", ...proof }] },
  ]);
  assert.equal(bento.calls[2]?.[0], "POST /agent-sessions/s1/finish?claim=c1");
  bento.close();
});

test("a runner hands over what to do this time and what came before", async () => {
  const follows = { id: "s0", summary: "Saved", branch: "fix/save", pull_request: null };
  const session = { ...taken(60).session, instructions: "Handle the empty case", from_branch: "fix/save", follows: "s0" };
  const bento = await fake((call) =>
    call === "POST /agent-sessions/claim"
      ? { json: { ...taken(60), session, follows } }
      : { json: { status: "running", lease_seconds: 60 } },
  );
  let got: unknown;
  await runOnce({
    client: bento.client,
    workspace: "w1",
    name: "laptop",
    handle: async (run) => {
      got = [run.session.instructions, run.session.from_branch, run.follows];
    },
  });
  assert.deepEqual(got, ["Handle the empty case", "fix/save", follows]);
  bento.close();
});

test("nothing to take is no run", async () => {
  const bento = await fake(() => ({ status: 204 }));
  const handle = async () => assert.fail("no session");
  assert.equal(await runOnce({ client: bento.client, workspace: "w1", name: "laptop", wait: 0, handle }), false);
  bento.close();
});

test("a cancel aborts the run, and a throw fails it", async () => {
  const bento = await fake((call) =>
    call === "POST /agent-sessions/claim" ? { json: taken(0.03) } : { json: { status: "canceled", lease_seconds: 60 } },
  );
  await runOnce({
    client: bento.client,
    workspace: "w1",
    name: "laptop",
    wait: 0,
    handle: (run) => new Promise((resolve) => run.signal.addEventListener("abort", () => resolve())),
  });
  assert.ok(bento.calls.some(([call]) => call === "POST /agent-sessions/s1/heartbeat?claim=c1"));
  assert.ok(!bento.calls.some(([call]) => call.includes("/finish")), "canceled: Bento already ended it");
  bento.close();

  const failing = await fake((call) =>
    call === "POST /agent-sessions/claim" ? { json: taken(60) } : { json: { status: "failed", lease_seconds: 60 } },
  );
  const handle = async () => {
    throw new Error("No such repository");
  };
  await runOnce({ client: failing.client, workspace: "w1", name: "laptop", wait: 0, handle });
  assert.deepEqual(failing.calls.at(-1), ["POST /agent-sessions/s1/finish?claim=c1", { status: "failed", summary: "No such repository" }]);
  failing.close();
});

test("a run waits for a person's answer, then goes on", async () => {
  let asked = 0;
  const bento = await fake((call) => {
    if (call === "POST /agent-sessions/claim") return { json: taken(0.03) };
    // The second heartbeat after the question carries the answer.
    if (call.includes("/heartbeat") && asked > 0 && ++asked > 2) return { json: { status: "waiting", lease_seconds: 60, answer: "Approve" } };
    if (call.startsWith("PATCH") && asked === 0) asked = 1;
    return { json: { status: "running", lease_seconds: 60 } };
  });
  let got = "";
  await runOnce({
    client: bento.client,
    workspace: "w1",
    name: "laptop",
    wait: 0,
    handle: async (run) => {
      got = await run.ask("A plan to approve", ["Approve", "Reject"]);
    },
  });
  assert.equal(got, "Approve");
  const reports = bento.calls.filter(([call]) => call.startsWith("PATCH")).map(([, sent]) => sent);
  assert.deepEqual(reports, [{ status: "waiting", waiting_for: "A plan to approve", choices: ["Approve", "Reject"] }, { status: "running" }]);
  bento.close();
});
