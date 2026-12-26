// openDocument against a server that speaks the live protocol, as crates/bento-server/src/api/live.rs does.
import assert from "node:assert/strict";
import type { AddressInfo } from "node:net";
import { test } from "node:test";

import { WebSocketServer } from "ws";
import * as Y from "yjs";

import type { LiveMessage, LiveRequest } from "../src/client/types.gen.ts";
import { heardOf, openDocument } from "../src/documents.ts";

const ID = "0199a298-e62e-7b76-8fa3-bec16c03325a";
const b64 = (data: Uint8Array) => Buffer.from(data).toString("base64");
const raw = (text: string) => new Uint8Array(Buffer.from(text, "base64"));

/** Holds one document, answers `open` by its id, and sends every edit back to everyone, as saved. */
async function server(options: { refuse?: boolean } = {}) {
  const held = new Y.Doc();
  held.getText("markdown").insert(0, "# Plan\n");
  const asked: LiveRequest[] = [];
  const keys: string[] = [];
  const wss = new WebSocketServer({ port: 0 });
  wss.on("connection", (socket, req) => {
    keys.push(req.headers.authorization ?? "");
    const say = (m: LiveMessage) => socket.send(JSON.stringify(m));
    say({ type: "reload", last: 0 });
    socket.on("message", (data) => {
      const request = JSON.parse(String(data)) as LiveRequest;
      asked.push(request);
      if (request.type === "open" && options.refuse) {
        say({ type: "document_closed", issue: request.issue });
      } else if (request.type === "open") {
        const update = Y.encodeStateAsUpdate(held, request.has ? raw(request.has) : undefined);
        say({ type: "document", issue: ID, update: b64(update), has: b64(Y.encodeStateVector(held)) });
      } else if (request.type === "edit") {
        Y.applyUpdate(held, raw(request.update));
        wss.clients.forEach((c) => c.send(JSON.stringify({ type: "edits", issue: ID, updates: [request.update] })));
      }
    });
  });
  await new Promise((resolve) => wss.once("listening", resolve));
  const baseUrl = `http://127.0.0.1:${(wss.address() as AddressInfo).port}`;
  return { held, asked, keys, baseUrl, stop: () => wss.close() };
}

test("what is written is sent, saved, and seen by the others", async () => {
  const s = await server();
  const options = { baseUrl: s.baseUrl, token: "bento_k", workspace: "w1", issue: "ENG-1" };
  const [ann, bob] = [openDocument(options), openDocument(options)];
  await Promise.all([ann.ready, bob.ready]);
  assert.equal(ann.text.toString(), "# Plan\n");
  assert.deepEqual(s.keys, ["Bearer bento_k", "Bearer bento_k"]);
  assert.equal(s.asked[0]?.issue, "ENG-1");

  ann.text.insert(ann.text.length, "Ship it.\n");
  await ann.saved();
  assert.equal(s.held.getText("markdown").toString(), "# Plan\nShip it.\n");
  const edit = s.asked.find((r) => r.type === "edit");
  assert.equal(edit?.issue, ID, "named as the server named it");
  while (bob.text.toString() !== "# Plan\nShip it.\n") await new Promise((r) => setTimeout(r, 10));
  ann.close();
  bob.close();
  s.stop();
});

test("what was written offline is sent once the document opens", async () => {
  const s = await server();
  const doc = new Y.Doc();
  Y.applyUpdate(doc, Y.encodeStateAsUpdate(s.held));
  doc.getText("markdown").insert(0, "Draft. ");
  const again = openDocument({ baseUrl: s.baseUrl, token: "bento_k", workspace: "w1", issue: ID, doc });
  await again.ready;
  await again.saved();
  assert.equal(s.held.getText("markdown").toString(), "Draft. # Plan\n");
  again.close();
  s.stop();
});

test("a document that may not be opened fails, and so does waiting for it", async () => {
  const s = await server({ refuse: true });
  const refused = openDocument({ baseUrl: s.baseUrl, token: "bento_k", workspace: "w1", issue: "ENG-9" });
  await assert.rejects(refused.ready, /cannot be opened/);
  await assert.rejects(refused.saved(), /cannot be opened/);
  s.stop();
});

test("a message that is not what the protocol says is dropped", () => {
  assert.equal(heardOf("not json"), undefined);
  assert.equal(heardOf(JSON.stringify({ type: "document", issue: ID, update: 1, has: "" })), undefined);
  assert.equal(heardOf(JSON.stringify({ type: "edits", issue: ID, updates: ["a", 2] })), undefined);
  assert.equal(heardOf(JSON.stringify({ type: "here", issue: ID })), undefined);
  assert.deepEqual(heardOf(JSON.stringify({ type: "edits", issue: ID, updates: ["a"], extra: true })), {
    type: "edits",
    issue: ID,
    updates: ["a"],
  });
});
