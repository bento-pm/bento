import assert from "node:assert/strict";
import { test } from "node:test";
import { type News, Over, Run } from "../src/run.ts";

const session = (status: string, more = {}) => ({ session: { id: "s", status, ...more }, issue: { identifier: "ENG-1", title: "Try" } });

/** Bento, as a list of what it answers to `<method> <end of path>`, the last one repeated. */
function bento(answers: Record<string, [number, unknown?][]>, before?: string) {
  const [calls, news, kept] = [[] as string[], [] as News[], new Map<string, string>()];
  if (before) kept.set("bento-shell:claim:d", before);
  globalThis.fetch = (async (at: string, init: RequestInit) => {
    const name = `${init.method} ${at.replace("/api/v1/workspaces/w/agent-sessions", "")}`;
    calls.push(`${name}${init.body ? ` ${init.body}` : ""}`);
    const known = answers[name.replace(/\?.*/, "")];
    assert.ok(known, name);
    const [status, body] = known.length > 1 ? known.shift()! : known[0]!;
    return new Response(status === 204 ? null : JSON.stringify(body ?? {}), { status });
  }) as typeof fetch;
  const storage = { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v), removeItem: (k: string) => void kept.delete(k) };
  const run = new Run("w", "s", { token: async (refused) => (refused ? "new" : "old") }, (n) => news.push(n), storage);
  return { run, calls, news, kept };
}
const claimed = (claim: string) => ({ claim, settings: {}, lease_seconds: 60, ...session("running") });

test("a session held elsewhere is taken once it is let go", async () => {
  const { run, news, calls } = bento({ "POST /claim": [[204], [204], [200, claimed("a")]], "GET /s": [[200, session("running", { runner: "laptop" })]] });
  await run.take("d");
  assert.equal(run.claimed.claim, "a");
  assert.deepEqual(news, [{ is: "held", by: "laptop" }, { is: "held", by: "laptop" }]);
  assert.match(calls[0]!, /"wait":0/);
  assert.match(calls.at(-1)!, /"wait":20/);
});

test("a session that is over is not waited for", async () => {
  const { run } = bento({ "POST /claim": [[204]], "GET /s": [[200, session("canceled")]] });
  await assert.rejects(run.take("d"), (e) => e instanceof Over && e.status === "canceled");
});

test("a tab opened again goes on with its claim, or takes a new one when it ran out", async () => {
  const same = bento({ "POST /s/heartbeat": [[200, { status: "running" }]] }, JSON.stringify(claimed("a")));
  await same.run.take("d");
  assert.deepEqual(same.calls, ["POST /s/heartbeat?claim=a"]);
  const late = bento({ "POST /s/heartbeat": [[409]], "POST /claim": [[200, claimed("b")]] }, JSON.stringify(claimed("a")));
  await late.run.take("d");
  assert.equal(late.run.claimed.claim, "b");
  const other = { ...claimed("a"), session: { id: "another" } };
  const fresh = bento({ "POST /claim": [[200, claimed("c")]] }, JSON.stringify(other));
  await fresh.run.take("d");
  assert.equal(fresh.calls.length, 1);
});

test("a lease that ran out is taken again, unless someone else has it", async () => {
  const { run, news } = bento({
    "POST /claim": [[200, claimed("a")], [200, claimed("b")], [204]],
    "POST /s/heartbeat": [[409]],
    "GET /s": [[200, session("running", { runner: "laptop" })]],
  });
  await run.take("d");
  await run.beat();
  assert.equal(run.claimed.claim, "b");
  await run.beat();
  assert.deepEqual(news, [{ is: "running" }, { is: "lost" }]);
});

test("a canceled session ends, and is not reported on any more", async () => {
  const { run, calls, kept } = bento({ "POST /claim": [[200, claimed("a")]], "POST /s/heartbeat": [[200, { status: "canceled" }]] });
  await run.take("d");
  await run.beat();
  assert.equal(await run.over, "canceled");
  await run.beat();
  assert.equal(calls.length, 2);
  assert.equal(kept.size, 0);
});

test("a refused token is renewed once", async () => {
  const { run, calls } = bento({ "GET /s": [[401], [200, session("pending")]] });
  assert.equal((await run.read()).session.status, "pending");
  assert.equal(calls.length, 2);
});

test("an answer comes back, and the session works again", async () => {
  const { run, calls } = bento({
    "POST /claim": [[200, claimed("a")]],
    "PATCH /s": [[200, { status: "waiting" }], [200, { status: "running" }]],
    "POST /s/heartbeat": [[200, { status: "waiting", answer: "Yes" }]],
  });
  await run.take("d");
  const asked = run.ask("Merge?", ["Yes", "No"], new AbortController().signal);
  await assert.rejects(run.ask("And this?", [], new AbortController().signal), /already/);
  assert.equal(await asked, "Yes");
  assert.match(calls.at(-1)!, /PATCH .*"status":"running"/);
});

test("no one waits any more once the guest gave up", async () => {
  const { run, calls } = bento({ "POST /claim": [[200, claimed("a")]], "PATCH /s": [[200, { status: "running" }]] });
  await run.take("d");
  const stop = new AbortController();
  const asked = run.ask("Merge?", [], stop.signal);
  stop.abort();
  await assert.rejects(asked, /No longer/);
  assert.match(calls.at(-1)!, /"status":"running"/);
});

test("the disk is written before Bento says that the session is over", async () => {
  const { run, calls } = bento({ "POST /claim": [[200, claimed("a")]], "POST /s/finish": [[200, { status: "succeeded" }]] });
  await run.take("d");
  run.beforeEnd = async () => void calls.push("written");
  await run.finish({ status: "succeeded", summary: "Done" });
  assert.deepEqual(calls.slice(1).map((call) => call.split("?")[0]), ["written", "POST /s/finish"]);
});
