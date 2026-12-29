import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal } from "@xterm/xterm";
import type { KernelHandle, Pty } from "unkernel";
import { docked, tell } from "./dock.ts";
import { t } from "./text.ts";

interface One {
  tab: HTMLButtonElement;
  panel: HTMLElement;
  term: Terminal;
  fit: FitAddon;
}

/** The shortcuts of the page. Ctrl+Shift+T is the browser's: no page gets it. */
const isOurs = (e: KeyboardEvent) => e.ctrlKey && e.shiftKey && ["Enter", "ArrowUp", "ArrowDown"].includes(e.key);

/** One pty for each tab. */
export class Terminals {
  #all: One[] = [];
  #shown: One | undefined;
  #count = 0;
  #reader = false;
  readonly #vm: KernelHandle;
  readonly #tabs: HTMLElement;
  readonly #panels: HTMLElement;
  readonly #add: HTMLButtonElement;

  constructor(vm: KernelHandle, tabs: HTMLElement, panels: HTMLElement, add: HTMLButtonElement) {
    this.#vm = vm;
    this.#tabs = tabs;
    this.#panels = panels;
    this.#add = add;
    new ResizeObserver(() => this.#shown?.fit.fit()).observe(panels);
    document.addEventListener("keydown", (e) => {
      if (!isOurs(e) || document.querySelector("dialog[open]")) return;
      e.preventDefault();
      if (e.key === "Enter") add.click();
      else if (e.key === "ArrowDown") this.enter();
      // From the terminal to the page, then from the page to Bento.
      else if (docked && !this.#panels.contains(document.activeElement)) tell({ bento: "leave" });
      else this.#shown?.tab.focus();
    });
    // The tabs of the ARIA guide: arrows move between them.
    tabs.addEventListener("keydown", (e) => {
      const at = this.#all.findIndex((one) => one === this.#shown);
      const step = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
      if (!step || at < 0) return;
      const next = this.#all.at((at + step) % this.#all.length);
      if (next) this.#show(next, false);
      next?.tab.focus();
    });
  }

  enter(): void {
    this.#shown?.term.focus();
  }

  set reader(on: boolean) {
    this.#reader = on;
    for (const one of this.#all) one.term.options.screenReaderMode = on;
  }

  #show(one: One, enter = true): void {
    this.#shown = one;
    for (const each of this.#all) {
      const on = each === one;
      each.tab.ariaSelected = String(on);
      each.tab.tabIndex = on ? 0 : -1;
      each.panel.hidden = !on;
    }
    one.fit.fit();
    // In the dock, never from under the hands of someone who writes in Bento.
    if (enter && (!docked || document.hasFocus())) one.term.focus();
  }

  #close(one: One): void {
    const at = this.#all.indexOf(one);
    this.#all.splice(at, 1);
    one.term.dispose();
    one.tab.remove();
    one.panel.remove();
    if (this.#shown !== one) return;
    this.#shown = undefined;
    const next = this.#all[Math.max(0, at - 1)];
    if (next) this.#show(next);
    else this.#add.focus();
  }

  async open(program: { name?: string; args: string[] }): Promise<void> {
    const n = ++this.#count;
    const tab = document.createElement("button");
    Object.assign(tab, { type: "button", id: `tab-${n}`, role: "tab", textContent: program.name ?? t("terminal", { n: String(n) }) });
    tab.setAttribute("aria-controls", `panel-${n}`);
    const panel = document.createElement("div");
    Object.assign(panel, { id: `panel-${n}`, role: "tabpanel" });
    panel.setAttribute("aria-labelledby", tab.id);
    this.#tabs.append(tab);
    this.#panels.append(panel);

    const term = new Terminal({
      cursorBlink: !matchMedia("(prefers-reduced-motion: reduce)").matches,
      fontFamily: "ui-monospace, 'JetBrains Mono', Menlo, Consolas, monospace",
      fontSize: 14,
      scrollback: 10_000,
      screenReaderMode: this.#reader,
      theme: { background: "#111212", foreground: "#e2e3e5" },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    // What the guest prints is text: a link opens only when clicked, in a tab that knows nothing of this one.
    term.loadAddon(new WebLinksAddon((_, uri) => void window.open(uri, "_blank", "noopener,noreferrer")));
    term.attachCustomKeyEventHandler((e) => this.#key(e, term));
    term.open(panel);
    const one: One = { tab, panel, term, fit };
    this.#all.push(one);
    tab.addEventListener("click", () => this.#show(one));
    this.#show(one);

    let pty: Pty;
    try {
      pty = await this.#vm.spawn("bash", program.args, { cols: term.cols, rows: term.rows });
    } catch (e) {
      term.write(String(e));
      return;
    }
    if (pty.cols !== term.cols || pty.rows !== term.rows) pty.resize(term.cols, term.rows);
    const send = (data: string | Uint8Array) => void pty.write(data).catch(() => {});
    term.onData(send);
    term.onBinary((data) => send(Uint8Array.from(data, (c) => c.charCodeAt(0))));
    term.onResize(({ cols, rows }) => pty.resize(cols, rows));
    // One at a time: a program that prints a lot waits for the terminal.
    const shown = pty.output.pipeTo(new WritableStream({ write: (bytes) => new Promise<void>((done) => term.write(bytes, done)) }));
    void Promise.allSettled([pty.ended, shown]).then(([end]) => {
      // Linux itself stopped: what was on the screen stays.
      if (end.status === "fulfilled" && end.value.type !== "lost") this.#close(one);
    });
  }

  /** False: the browser's, or the page's, not the program's. */
  #key(e: KeyboardEvent, term: Terminal): boolean {
    if (isOurs(e)) return false;
    // The browser copies and pastes; without a selection, Ctrl+C interrupts.
    const plain = (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey;
    return !(plain && (e.key === "v" || (e.key === "c" && term.hasSelection())));
  }
}
