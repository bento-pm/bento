import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { bento, issueText } from "../src/command.ts";
import { clonePath, SETUP } from "../src/setup.ts";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

test("the page and the disk image have the same unkernel", () => {
  const image = /^export UNKERNEL_VERSION=(.+)$/m.exec(read("../../guest/build"))?.[1];
  assert.equal(JSON.parse(read("../package.json")).dependencies.unkernel, image);
});

test("a clone goes under its owner, and never out of /data/work", () => {
  for (const at of ["https://github.com/bento-pm/bento.git", "https://github.com/bento-pm/bento/", "git@github.com:bento-pm/bento.git", "ssh://git@github.com/bento-pm/bento"])
    assert.equal(clonePath(at), "/data/work/bento-pm/bento", at);
  assert.equal(clonePath("https://git.example/deep/group/one.js"), "/data/work/group/one.js");
  for (const bad of ["", "bento", "https://github.com/", "https://x.example/a/..", "https://x.example/a/b;c", "--upload-pack=x"]) assert.equal(clonePath(bad), undefined, bad);
});

test("the first terminal installs, clones, then runs the command, whatever fails before", () => {
  const dir = mkdtempSync(join(tmpdir(), "setup-"));
  const said = join(dir, "said");
  const script = (name: string, code: string) => {
    writeFileSync(join(dir, name), `#!/bin/sh\necho "${name} $*" >>"${said}"\n${code}\n`);
    chmodSync(join(dir, name), 0o755);
  };
  script("mise", '[ "$4" != broken ]');
  script("sudo", "");
  script("git", '[ "$1" = clone ] && mkdir -p "$4/.git"; exit 0');
  // The shell it becomes.
  script("bash", "");
  const run = (...args: string[]) => {
    writeFileSync(said, "");
    const env = { PATH: `${dir}:/usr/bin:/bin`, HOME: dir };
    return [execFileSync("/bin/bash", ["-c", SETUP, "bento", ...args], { env, encoding: "utf8" }), readFileSync(said, "utf8")] as const;
  };
  const clone = join(dir, "work/one");
  mkdirSync(join(dir, "work"));
  const [out, calls] = run("https://x.example/a/one", clone, "topic", 'echo "here: $PWD"', "node@24", "broken");
  assert.match(out, /broken is not installed/);
  assert.ok(out.includes(`here: ${clone}`));
  assert.deepEqual(calls.trim().split("\n"), [
    "mise use -g -- node@24",
    "mise use -g -- broken",
    "sudo install -d -o user /data/work",
    `git clone -- https://x.example/a/one ${clone}`,
    "git fetch origin topic",
    "git switch topic",
    "bash -l",
  ]);
  // There already: nothing is cloned again.
  assert.equal(run("https://x.example/a/one", clone, "", "false")[1], "bash -l\n");
  assert.equal(run("", "", "", "")[1], "bash -l\n");
});

const claimed = {
  session: { instructions: "Only the tests." },
  issue: { identifier: "ENG-1", title: "Try", description: "Do it." },
  criteria: [{ text: "It works" }],
  follows: { summary: "Half of it", branch: "eng-1" },
};

test("the issue, in Markdown", () => {
  assert.equal(
    issueText(claimed as never),
    "# ENG-1: Try\n\nDo it.\n\n## Done when\n\n- It works\n\n## This time\n\nOnly the tests.\n\n## Before this session\n\nHalf of it\n\nBranch: eng-1\n",
  );
});

test("what the guest may say to Bento", async () => {
  const said: unknown[] = [];
  const run = {
    claimed,
    step: async (step: unknown) => void said.push(step),
    ask: async (...asked: unknown[]) => (said.push(asked.slice(0, 2)), "Yes"),
    finish: async (end: unknown) => void said.push(end),
  } as never;
  const call = (...args: string[]) => bento(args, run, new AbortController().signal);
  await call("step", "message", "Reading", "the code");
  assert.equal(await call("wait", "Merge?", "Yes", "No"), "Yes\n");
  await call("finish", "succeeded", "--pr", "https://x.example/1", "Done", "it");
  assert.deepEqual(said, [
    { kind: "message", text: "Reading the code" },
    ["Merge?", ["Yes", "No"]],
    { status: "succeeded", summary: "Done it", pull_request: "https://x.example/1", branch: undefined },
  ]);
  for (const bad of [[], ["step", "message"], ["wait"], ["finish", "canceled", "x"], ["finish", "failed"], ["finish", "failed", "--pr"], ["token"]])
    await assert.rejects(call(...bad), /Usage/, bad.join(" "));
});
