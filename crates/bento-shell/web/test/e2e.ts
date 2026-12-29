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

/** A new session, with the address that its button opens. */
async function start(title: string) {
  const issue = `${workspace}/issues/${(await bento("POST", `${workspace}/teams/${team.id}/issues`, { title })).identifier}`;
  const [{ id }] = await bento("POST", `${issue}/agent-sessions`, { agent: agent.id });
  const session = async () => (await bento("GET", `${workspace}/agent-sessions/${id}`)).session;
  const actions: { object: string; url: string; open: string }[] = await bento("GET", `${issue}/extension-actions`);
  const action = actions.find(({ object }) => object === id);
  assert.ok(action, "no Open in browser on the session");
  assert.equal(action.open, "panel");
  return { url: action.url, session, at: `${issue}/agent-sessions/${id}` };
}
type Started = Awaited<ReturnType<typeof start>>;

async function opened(): Promise<Page> {
  page = await browser.newPage();
  page.on("pageerror", (error) => problems.push(error.message));
  page.on("console", (said) => /content security policy/i.test(said.text()) && problems.push(said.text()));
  return page;
}

async function consent(tab: Page): Promise<void> {
  await tab.waitForURL(/oauth\/consent/);
  const request = new URL(tab.url()).searchParams.get("request");
  const allowed = { workspaces: [workspace.split("/")[2]], sessions: true };
  const { redirect_to } = await bento("POST", `/oauth/requests/${request}/allow`, allowed);
  // That of the dock closes itself, maybe before this is done.
  await tab.goto(redirect_to).catch((error: unknown) => assert.ok(tab.isClosed(), String(error)));
}

/** Answers its question, and gives it back finished. */
async function answered({ session, at }: Started) {
  const asked = await until("its question", async () => (await session()).status === "waiting" && session());
  assert.deepEqual([asked.runner, asked.waiting_for, asked.choices], ["browser", "Ship it?", ["yes", "no"]]);
  await bento("POST", `${at}/answer`, { answer: "yes" });
  const ended = await until("its end", async () => (await session()).status === "succeeded" && session());
  assert.match(JSON.stringify(await bento("GET", `${at}/log`)), /Read: Buy tea/);
  return ended.summary;
}

async function inATab(title: string, first: boolean) {
  const started = await start(title);
  const tab = await opened();
  await tab.goto(started.url);
  if (first) await consent(tab);
  const summary = await answered(started);
  await tab.close();
  return summary;
}

async function inTheDock() {
  const started = await start("The third");
  const bentos = await opened();
  await bentos.goto(BENTO as string);
  // Signs in again, from the dock this time.
  await bentos.evaluate(() => localStorage.removeItem("bento-shell:refresh"));
  await bentos.waitForFunction(() => document.activeElement?.localName === "canvas");
  const open = (url: string) => (globalThis as unknown as { bentoDock(url: string, lang: string): boolean }).bentoDock(url, "en");
  assert.equal(await bentos.evaluate(open, "https://elsewhere.example/shell/"), false);
  assert.equal(await bentos.evaluate(open, started.url), true);
  const shell = bentos.frameLocator("#dock iframe");
  const [signing] = await Promise.all([browser.waitForEvent("page"), shell.locator("#sign").click()]);
  await consent(signing);
  await until("its question, in the dock", async () => (await started.session()).status === "waiting");

  // The keyboard: to a new terminal, whose keys Bento never sees, then back by the page of the dock.
  const focused = (what: string) => until(`the focus on ${what}`, () => shell.locator(`${what}:focus`).count().then(Boolean));
  const keys = () => bentos.evaluate(() => (globalThis as unknown as { keys: string }).keys);
  await bentos.bringToFront();
  await bentos.keyboard.press("Control+Shift+ArrowDown");
  await focused("textarea");
  await bentos.keyboard.press("Control+Shift+Enter");
  await until("a second terminal", async () => (await shell.locator("[role=tab]").count()) === 2);
  const typed = shell.locator(".xterm-rows").last();
  await until("its prompt", async () => (await typed.innerText()).trim());
  await bentos.keyboard.type("echo $((40+2)) > ~/dock; cat ~/dock\n");
  await until("what it typed", async () => /^42/m.test(await typed.innerText()));
  await bentos.keyboard.press("Control+Shift+ArrowUp");
  await focused("[role=tab]");
  await bentos.keyboard.press("Control+Shift+ArrowUp");
  await bentos.waitForFunction(() => document.activeElement?.localName === "canvas");
  assert.doesNotMatch(await keys(), /[a-z0-9]$/);
  await bentos.keyboard.press("c");
  assert.match(await keys(), /c$/);

  // Its height, with the keys that Bento does not see either, and the room it leaves.
  const handle = bentos.getByRole("separator", { name: "Height of the dock" });
  const canvas = () => bentos.evaluate(() => document.querySelector("canvas")?.getBoundingClientRect().height ?? 0);
  const [height, room] = [Number(await handle.getAttribute("aria-valuenow")), await canvas()];
  await handle.press("ArrowUp");
  await handle.press("x");
  assert.deepEqual([Number(await handle.getAttribute("aria-valuenow")), await canvas()], [height + 24, room - 24]);
  assert.match(await keys(), /c$/);
  await bentos.getByRole("button", { name: "Fold", exact: true }).click();
  assert.ok((await canvas()) > room + height - 24, "folded, it leaves the room to Bento");

  // Closing asks. Then to a tab, which finds the file written a moment ago, and goes on with the session.
  const said: string[] = [];
  bentos.once("dialog", (dialog) => (said.push(dialog.message()), dialog.dismiss()));
  await bentos.getByRole("button", { name: "Close" }).click();
  assert.match(said.join(), /stops the programs/);
  bentos.once("dialog", (dialog) => dialog.accept());
  const [tab] = await Promise.all([browser.waitForEvent("page"), bentos.getByRole("button", { name: "Open in a tab" }).click()]);
  page = tab;
  await until("Linux in the tab", () => tab.locator("[role=tab]").count().then(Boolean));
  assert.equal(await bentos.locator("#dock").count(), 0);
  await tab.keyboard.press("Control+Shift+Enter");
  const there = tab.locator(".xterm-rows").last();
  await until("its prompt, in the tab", async () => (await tab.locator("[role=tab]").count()) === 2 && (await there.innerText()).trim());
  await tab.keyboard.type("cat ~/dock\n");
  await until("the file of the dock", async () => /^42/m.test(await there.innerText()));
  await until("its question, in the tab", async () => /Waiting/.test(await tab.locator("#status").innerText()));
  return answered(started);
}

try {
  assert.equal(await inATab("The first", true), "yes, session 1");
  console.log("  Linux started, cloned the repository, reported, asked and finished");
  assert.equal(await inATab("The second", false), "yes, session 2");
  console.log("  the next session finds the files, without a new consent");
  // It started twice: in the dock, then in the tab.
  assert.equal(await inTheDock(), "yes, session 4");
  console.log("  in Bento's dock: signed in from there, kept its keys and its files, then moved to a tab");
  assert.deepEqual(problems, []);
} catch (error) {
  console.error(error, problems);
  if (page && !page.isClosed()) console.error(await page.locator("body").innerText());
  process.exitCode = 1;
} finally {
  await browser.close();
}
