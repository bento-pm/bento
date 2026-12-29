// The browser of scripts/shell-e2e, which starts what it talks to.
import assert from "node:assert/strict";
import { type Page, chromium } from "playwright-core";

const { BENTO, WORK, REPOSITORY } = process.env as Record<string, string>;
const browser = await chromium.launchPersistentContext(`${WORK}/chrome`, { channel: "chromium", locale: "en-US" });

async function bento(method: string, path: string, data?: unknown): Promise<any> {
  const answer = await browser.request.fetch(`${BENTO}/api/v1${path}`, { method, data });
  assert.ok(answer.ok(), `${method} ${path}: ${answer.status()} ${await answer.text()}`);
  return (await answer.text()) && answer.json();
}

async function until<T>(what: string, ready: () => Promise<T | false | undefined>): Promise<T> {
  for (const end = Date.now() + 60_000; Date.now() < end; await new Promise((then) => setTimeout(then, 250))) {
    const found = await ready();
    if (found) return found;
  }
  throw new Error(`not in a minute: ${what}`);
}

await bento("POST", "/session", { email: "admin@bento.local", password: "e2e-password-1" });
const workspace = `/workspaces/${(await bento("GET", "/me")).current_workspace}`;
const [team] = await bento("GET", `${workspace}/teams`);
await bento("POST", `${workspace}/extensions`, { url: `${BENTO}/shell`, scopes: ["sessions"] });
const { agent } = await bento("POST", `${workspace}/agents`, {
  name: "Browser",
  mode: "interactive",
  settings: {
    runs_on: ["browser"],
    repository: REPOSITORY,
    // Writes down each session at home, and finishes with what it read, what was answered and how many came before.
    command: `bento issue >> ~/seen; bento step message "Read: $(cat list.md)"
      bento finish succeeded "$(bento wait 'Ship it?' yes no), session $(grep -c '^# ' ~/seen)"`,
  },
});
await bento("PUT", `${workspace}/teams/${team.id}/members/${agent.id}`);

const problems: string[] = [];
let page: Page | undefined;

/** Opens a new session as its button does, answers its question, and gives it back finished. */
async function run(title: string, first: boolean) {
  const issue = `${workspace}/issues/${(await bento("POST", `${workspace}/teams/${team.id}/issues`, { title })).identifier}`;
  const [{ id }] = await bento("POST", `${issue}/agent-sessions`, { agent: agent.id });
  const session = async () => (await bento("GET", `${workspace}/agent-sessions/${id}`)).session;
  // The one its button opens.
  const actions: { object: string; url: string }[] = await bento("GET", `${issue}/extension-actions`);
  const url = actions.find((action) => action.object === id)?.url;
  assert.ok(url, "no Open in browser on the session");

  page = await browser.newPage();
  page.on("pageerror", (error) => problems.push(error.message));
  page.on("console", (said) => /content security policy/i.test(said.text()) && problems.push(said.text()));
  await page.goto(url);
  if (first) {
    await page.waitForURL(/oauth\/consent/);
    const request = new URL(page.url()).searchParams.get("request");
    const allowed = { workspaces: [workspace.split("/")[2]], sessions: true };
    await page.goto((await bento("POST", `/oauth/requests/${request}/allow`, allowed)).redirect_to);
  }

  const asked = await until("its question", async () => (await session()).status === "waiting" && session());
  assert.deepEqual([asked.runner, asked.waiting_for, asked.choices], ["browser", "Ship it?", ["yes", "no"]]);
  await bento("POST", `${issue}/agent-sessions/${id}/answer`, { answer: "yes" });
  const ended = await until("its end", async () => (await session()).status === "succeeded" && session());
  assert.match(JSON.stringify(await bento("GET", `${issue}/agent-sessions/${id}/log`)), /Read: Buy tea/);
  await page.close();
  return ended;
}

try {
  assert.equal((await run("The first", true)).summary, "yes, session 1");
  console.log("  Linux started, cloned the repository, reported, asked and finished");
  assert.equal((await run("The second", false)).summary, "yes, session 2");
  console.log("  the next session finds the files, without a new consent");
  assert.deepEqual(problems, []);
} catch (error) {
  console.error(error, problems);
  if (page && !page.isClosed()) console.error(await page.locator("body").innerText());
  process.exitCode = 1;
} finally {
  await browser.close();
}
