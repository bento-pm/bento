import "@xterm/xterm/css/xterm.css";
import "./style.css";
import { checkSupport, type KernelHandle, opfsAvailable } from "unkernel";
import { Auth, Lacking, SignedOut } from "./auth.ts";
import { bento } from "./command.ts";
import { boot, clear, imageOf, lockDisk, save, stop } from "./guest.ts";
import { type News, Over, Refused, Run } from "./run.ts";
import { clonePath, SETUP } from "./setup.ts";
import { Terminals } from "./terminals.ts";
import { language, t } from "./text.ts";

const el = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const status = (text: string) => (el("status").textContent = text);
const why = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** What is wrong, by subject: one that is over takes its line away. */
const wrong = new Map<string, string>();
function alert(about: string, text?: string): void {
  if (text) wrong.set(about, text);
  else wrong.delete(about);
  const said = [...wrong.values()].join("\n");
  if (el("alert").textContent !== said) el("alert").textContent = said;
  el("alert").hidden = !said;
}

interface Field {
  name: string;
  label: string;
  options?: [string, string][];
  type?: "textarea" | "url";
  required?: boolean;
}

/** What they filled in, or undefined when they changed their mind. */
async function ask(title: string, text: string | undefined, fields: Field[]): Promise<Record<string, string> | undefined> {
  const inputs = fields.map(({ name, options, type, required = true }) => {
    const input = document.createElement(options ? "select" : type === "textarea" ? "textarea" : "input");
    Object.assign(input, { name, required, maxLength: 4000 });
    if (type === "url") (input as HTMLInputElement).type = "url";
    if (input instanceof HTMLSelectElement) input.append(...(options ?? []).map(([value, label]) => new Option(label, value)));
    return input;
  });
  const shown = inputs.map((input, i) => {
    const label = document.createElement("label");
    label.append(fields[i]?.label ?? "", input);
    return label;
  });
  const said = document.createElement("p");
  said.textContent = text ?? "";
  el("ask-title").textContent = title;
  el("ask-fields").replaceChildren(...(text ? [said] : []), ...shown);
  const dialog = el<HTMLDialogElement>("ask");
  dialog.returnValue = "";
  dialog.showModal();
  await new Promise((closed) => dialog.addEventListener("close", closed, { once: true }));
  return dialog.returnValue === "yes" ? Object.fromEntries(inputs.map((i) => [i.name, i.value.trim()])) : undefined;
}

function show(news: News): void {
  alert("bento", { silent: t("silent"), lost: t("lost") }[news.is as string]);
  switch (news.is) {
    case "held":
      return void status(t("held", { runner: news.by }));
    case "running":
      return void status(t("running"));
    case "waiting":
      return void status(t("waitingFor"));
    case "answered":
      return void status(t("answered", { answer: news.answer }));
    case "failed":
      return alert("bento", news.error instanceof SignedOut ? t("signedOut") : why(news.error));
  }
}

const auth = new Auth();

/** Lets the guest's network in, again each time the token is another one (ADR-0043). */
function network(at: string): () => Promise<void> {
  let given = "";
  return async () => {
    const token = await auth.token();
    if (token === given) return;
    const answer = await fetch(at, { method: "POST", credentials: "same-origin", headers: { authorization: `Bearer ${token}` } });
    if (!answer.ok) throw new Error(`HTTP ${answer.status}`);
    given = token;
  };
}

async function start(): Promise<void> {
  const query = new URLSearchParams(location.search);
  const support = await checkSupport();
  if (!support.ok) return alert("start", `${t("unsupported")}\n${support.problems.join("\n")}`);
  if (!(await opfsAvailable())) return alert("start", t("noStorage"));

  const back = auth.kept(query);
  const workspace = back?.workspace ?? query.get("workspace");
  const session = back?.session ?? query.get("session");
  if (!workspace || !session) return alert("start", t("noSession"));
  const here = `/shell/?${new URLSearchParams({ workspace, session })}`;
  history.replaceState(null, "", here);
  status(t("signingIn"));
  if (back) await auth.signedIn(query, back);

  const run = new Run(workspace, session, auth, show, localStorage);
  const read = await run.read().catch((e: unknown) => {
    // Never signed in, or as someone else, or not for this workspace: ask, once.
    const again = e instanceof SignedOut || (e instanceof Refused && [401, 403, 404].includes(e.status));
    if (again && !back) return auth.signIn({ workspace, session });
    throw e;
  });
  const { issue } = read;
  document.title = `${issue.identifier} · Bento`;
  el("title").textContent = `${issue.identifier} ${issue.title}`;

  // Before the claim: a session that waits for the disk is not one that runs. One disk for each person and workspace.
  const disk = `bento-${read.session.started_by}`;
  await lockDisk(disk, issue.identifier, status);
  status(t("claiming"));
  await run.take(disk);
  timer = new Worker(new URL("./beat.ts", import.meta.url), { type: "module" });
  timer.onmessage = () => void beat();
  // Only a link for people: the session runs without it.
  run.report({ status: "running", external_url: location.origin + here }).catch((e: unknown) => console.warn(e));

  status(t("booting"));
  void navigator.storage.persist();
  const { settings } = run.claimed;
  const text = (name: string) => (typeof settings[name] === "string" ? settings[name].trim() : "");
  const tools = Array.isArray(settings.tools) ? settings.tools.filter((tool) => typeof tool === "string" && tool) : [];
  const repository = text("repository");
  const path = clonePath(repository) ?? "";
  if (repository && !path) throw new Error(`repository: ${repository}`);
  const image = await imageOf(settings.image);
  const at = `/shell/wisp/${encodeURIComponent(workspace)}/${encodeURIComponent(session)}`;
  const let_in = network(at);
  const reach = () => let_in().then(() => alert("network"), (e: unknown) => alert("network", t("noNetwork", { why: why(e) })));
  await reach();
  const vm = await boot({
    image,
    disk,
    network: at,
    command: (c) => bento(c.args, run, c.signal),
    onDiskError: (e) => alert("disk", t("diskFailed", { why: why(e) })),
  });

  let beats = 0;
  async function beat(): Promise<void> {
    await run.beat();
    if (ended || !booted) return;
    void save(vm);
    await reach();
    // Once a minute: a guest whose disk is gone only says that programs fail.
    if (++beats % 3) return;
    const there = await fetch(image, { method: "HEAD", cache: "no-store" }).then((answer) => answer.ok, () => false);
    alert("image", there ? undefined : t("imageGone"));
  }
  booted = true;
  run.beforeEnd = () => save(vm);
  // The browser asks before it closes the page, which stops the programs. The disk is written meanwhile.
  addEventListener("beforeunload", (e) => {
    if (ended) return;
    e.preventDefault();
    void save(vm);
  });
  status(t("running"));

  const add = el<HTMLButtonElement>("new");
  const terminals = new Terminals(vm, el("tabs"), el("panels"), add);
  reader(terminals);
  el("bar").hidden = el("actions").hidden = false;
  const shell = ["-lc", 'cd "$1" 2>/dev/null; exec bash -l', "shell", path || "/home/user"];
  add.addEventListener("click", () => void terminals.open({ args: shell }));
  const branch = run.claimed.session.from_branch ?? "";
  void terminals.open({ name: t("agent"), args: ["-lc", SETUP, "bento", repository, path, branch, text("command"), ...(tools as string[])] });

  buttons(run, vm, disk);
  void vm.exited.then(({ reason }) => {
    if (!ended) alert("linux", t("crashed", { why: reason }));
    ended = true;
    timer?.terminate();
    add.disabled = true;
  });
  void run.over.then(async (how) => {
    ended = true;
    el<HTMLButtonElement>("waiting").disabled = el<HTMLButtonElement>("finish").disabled = true;
    wrong.clear();
    alert("bento");
    status(t(how === "canceled" ? "stopped" : "finished"));
    // Someone wants it to stop. Finished by the person or their agent, its terminals stay, to be read.
    if (how === "canceled") await stop(vm);
  });
}

/** Stopped, it lets the session go back to whoever runs it next. */
let timer: Worker | undefined;
let booted = false;
let ended = false;

function reader(terminals: Terminals): void {
  const box = el<HTMLInputElement>("reader");
  const kept = localStorage.getItem("bento-shell:reader");
  // No browser says that a screen reader is there: less motion is the closest.
  box.checked = kept ? kept === "yes" : matchMedia("(prefers-reduced-motion: reduce)").matches;
  terminals.reader = box.checked;
  box.addEventListener("change", () => {
    localStorage.setItem("bento-shell:reader", box.checked ? "yes" : "no");
    terminals.reader = box.checked;
  });
}

function buttons(run: Run, vm: KernelHandle, disk: string): void {
  let waiting: AbortController | undefined;
  const failed = (e: unknown) => alert("action", why(e));
  const button = el("waiting");
  button.addEventListener("click", async () => {
    alert("action");
    if (waiting) return waiting.abort();
    const said = await ask(t("waiting"), undefined, [{ name: "what", label: t("what"), type: "textarea" }]);
    if (!said) return;
    waiting = new AbortController();
    const { signal } = waiting;
    button.textContent = t("resume");
    await run.ask(said.what ?? "", [], signal).catch((e: unknown) => signal.aborted || failed(e));
    waiting = undefined;
    button.textContent = t("waiting");
  });
  el("finish").addEventListener("click", async () => {
    alert("action");
    const said = await ask(t("finish"), undefined, [
      { name: "status", label: t("outcome"), options: [["succeeded", t("succeeded")], ["failed", t("failed")]] },
      { name: "summary", label: t("summary"), type: "textarea" },
      { name: "pull_request", label: t("pullRequest"), type: "url", required: false },
    ]);
    if (!said) return;
    const status = said.status === "failed" ? "failed" : "succeeded";
    await run.finish({ status, summary: said.summary, pull_request: said.pull_request || undefined }).catch(failed);
  });
  el("clear").addEventListener("click", async () => {
    alert("action");
    if (!(await ask(t("clearTitle"), t("clearText"), []))) return;
    ended = true;
    try {
      await stop(vm);
      await clear(disk);
      location.reload();
    } catch (e) {
      failed(e);
    }
  });
}

document.documentElement.lang = language;
for (const id of ["waiting", "finish", "clear"] as const) el(id).textContent = t(id);
el("new").textContent = t("newTab");
el("keys").textContent = t("keys");
el("tabs").ariaLabel = t("terminals");
el("reader-label").textContent = t("reader");
el("ask-no").textContent = t("cancel");
el("ask-yes").textContent = t("confirm");
el("ask-no").addEventListener("click", () => el<HTMLDialogElement>("ask").close());
start().catch((e: unknown) => {
  timer?.terminate();
  status("");
  if (e instanceof Over) return alert("start", t("over", { status: t(e.status as "failed") }));
  if (e instanceof Lacking) return alert("start", t("lacking"));
  alert("start", e instanceof SignedOut ? t("refused") : t("failedStart", { why: why(e) }));
});
