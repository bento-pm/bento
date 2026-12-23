// The generated functions, through createBento, against a server that says what it was asked.
import assert from "node:assert/strict";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { test } from "node:test";

import { createBento, createComment, readTeams } from "../src/index.ts";

test("a call carries the key, and a refusal is thrown with what the server says", async () => {
  const asked: string[] = [];
  const server = createServer((req, res) => {
    asked.push(`${req.method} ${req.url} ${req.headers.authorization}`);
    if (req.method === "GET") {
      res.setHeader("Content-Type", "application/json");
      res.end(JSON.stringify([{ id: "t1", key: "ENG", name: "Engineering", private: false }]));
    } else {
      res.statusCode = 422;
      res.setHeader("Content-Type", "application/json");
      res.end(JSON.stringify({ message: "A comment must be between 1 and 10,000 characters." }));
    }
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const client = createBento({ baseUrl: `http://127.0.0.1:${(server.address() as AddressInfo).port}/`, token: "bento_k" });

  const { data: teams } = await readTeams({ client, path: { id: "w 1" } });
  assert.equal(teams?.[0]?.key, "ENG");
  await assert.rejects(
    createComment({ client, path: { id: "w1", issue: "ENG-1" }, body: { body: "" } }),
    (e: { response?: { status: number; data: { message: string } } }) =>
      e.response?.status === 422 && e.response.data.message.startsWith("A comment"),
  );
  assert.deepEqual(asked, [
    "GET /api/v1/workspaces/w%201/teams Bearer bento_k",
    "POST /api/v1/workspaces/w1/issues/ENG-1/comments Bearer bento_k",
  ]);
  server.close();
});
