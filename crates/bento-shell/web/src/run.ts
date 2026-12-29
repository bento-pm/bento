// The session, held for as long as the page is open: the runner protocol of ADR-0011, by the person who started it.
import type { ClaimedSession, SessionEnd, SessionReport, SessionState, SessionStep, SessionWithIssue } from "./api/types.gen.ts";

type Status = SessionState["status"];

/** Bento said no. */
export class Refused extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}
/** The session ended: nothing runs it any more. */
export class Over extends Error {
  readonly status: Status;
  constructor(status: Status) {
    super(status);
    this.status = status;
  }
}

const isOver = (status: Status) => status === "succeeded" || status === "failed" || status === "canceled";

export interface Tokens {
  token(refused?: string): Promise<string>;
}

/** What changed, for the page to show. `held`: by another runner, `by` its name. */
export type News =
  | { is: "held"; by: string }
  | { is: "running" | "waiting" | "silent" | "lost" }
  | { is: "answered"; answer: string }
  | { is: "failed"; error: unknown };

/** A tab opened after one that was closed goes on with its claim, whose lease would keep it out for a minute. */
export type Kept = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export class Run {
  claimed!: ClaimedSession;
  /** Settles once the session is over: how. */
  readonly over: Promise<Status>;
  #end!: (status: Status) => void;
  #ended = false;
  #answer: ((answer: string) => void) | undefined;
  #beating = false;
  readonly #at: string;
  readonly #session: string;
  readonly #tokens: Tokens;
  readonly #tell: (news: News) => void;
  readonly #kept: Kept;
  /** Where the claim is kept. */
  #key = "";

  constructor(workspace: string, session: string, tokens: Tokens, tell: (news: News) => void, kept: Kept) {
    this.#at = `/api/v1/workspaces/${encodeURIComponent(workspace)}/agent-sessions`;
    this.#session = session;
    this.#tokens = tokens;
    this.#tell = tell;
    this.#kept = kept;
    this.over = new Promise((resolve) => (this.#end = resolve));
  }

  async #call<T>(method: string, path: string, body?: unknown): Promise<T | undefined> {
    const claim = path !== "/claim" && this.claimed?.claim;
    const at = `${this.#at}${path}${claim ? `?claim=${encodeURIComponent(claim)}` : ""}`;
    const send = async (token: string) =>
      fetch(at, {
        method,
        // Only what the token allows: the page shares Bento's address, and its cookie.
        credentials: "omit",
        headers: { authorization: `Bearer ${token}`, ...(body === undefined ? {} : { "content-type": "application/json" }) },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
    const token = await this.#tokens.token();
    let answer = await send(token);
    if (answer.status === 401) answer = await send(await this.#tokens.token(token));
    if (answer.status === 204) return undefined;
    if (!answer.ok) {
      const problem = (await answer.json().catch(() => undefined)) as { message?: string } | undefined;
      throw new Refused(answer.status, problem?.message ?? `HTTP ${answer.status}`);
    }
    return (await answer.json()) as T;
  }

  get #one(): string {
    return `/${encodeURIComponent(this.#session)}`;
  }

  async read(): Promise<SessionWithIssue> {
    return (await this.#call<SessionWithIssue>("GET", this.#one)) as SessionWithIssue;
  }

  #hear(state: SessionState | undefined): void {
    if (!state) return;
    if (isOver(state.status)) return this.#close(state.status);
    if (state.answer && this.#answer) this.#answer(state.answer);
  }

  #close(status: Status): void {
    this.#ended = true;
    this.#kept.removeItem(this.#key);
    this.#end(status);
  }

  async #claim(wait: number): Promise<boolean> {
    const sent = { name: "browser", labels: ["browser"], session: this.#session, wait };
    const claimed = await this.#call<ClaimedSession>("POST", "/claim", sent);
    if (!claimed) return false;
    this.claimed = claimed;
    this.#kept.setItem(this.#key, JSON.stringify(claimed));
    return true;
  }

  /** Takes the session, once whoever holds it lets go. `disk`: locked, so no other tab here runs what it last ran. */
  async take(disk: string): Promise<void> {
    this.#key = `bento-shell:claim:${disk}`;
    const kept = this.#kept.getItem(this.#key);
    const before = kept ? (JSON.parse(kept) as ClaimedSession) : undefined;
    if (before?.session.id === this.#session) {
      this.claimed = before;
      try {
        this.#hear(await this.#call<SessionState>("POST", `${this.#one}/heartbeat`));
        if (!this.#ended) return;
      } catch (e) {
        if (!(e instanceof Refused) || e.status !== 409) throw e;
      }
    }
    for (let wait = 0; !(await this.#claim(wait)); wait = 20) {
      const { session } = await this.read();
      if (isOver(session.status)) throw new Over(session.status);
      if (session.status !== "pending") this.#tell({ is: "held", by: session.runner ?? "?" });
    }
  }

  /** Every 20 seconds: a third of the lease. */
  async beat(): Promise<void> {
    if (this.#ended || this.#beating) return;
    this.#beating = true;
    try {
      this.#hear(await this.#call<SessionState>("POST", `${this.#one}/heartbeat`));
      if (!this.#ended) this.#tell({ is: this.#answer ? "waiting" : "running" });
    } catch (e) {
      await this.#missed(e);
    } finally {
      this.#beating = false;
    }
  }

  async #missed(e: unknown): Promise<void> {
    if (!(e instanceof Refused)) {
      // Signed out for good, or a network that comes back.
      return this.#tell(e instanceof TypeError ? { is: "silent" } : { is: "failed", error: e });
    }
    if (e.status !== 409) return this.#tell(e.status >= 500 ? { is: "silent" } : { is: "failed", error: e });
    // The computer slept past the lease: back to work, unless someone else took it.
    try {
      if (await this.#claim(0)) return this.#tell({ is: "running" });
      const { session } = await this.read();
      if (isOver(session.status)) this.#close(session.status);
      else this.#tell({ is: "lost" });
    } catch {
      this.#tell({ is: "silent" });
    }
  }

  async report(report: SessionReport): Promise<void> {
    this.#hear(await this.#call<SessionState>("PATCH", this.#one, report));
  }

  async step(step: SessionStep): Promise<void> {
    this.#hear(await this.#call<SessionState>("POST", `${this.#one}/steps`, { steps: [step] }));
  }

  /** What to do before Bento says that it is over, and the person closes the page. */
  beforeEnd: () => Promise<unknown> = async () => {};

  async finish(end: SessionEnd): Promise<void> {
    await this.beforeEnd();
    await this.#call<SessionState>("POST", `${this.#one}/finish`, end);
    this.#close(end.status);
  }

  /** Waits for a person's answer in Bento, or for `signal`: then no one waits any more. */
  async ask(waiting_for: string, choices: string[], signal: AbortSignal): Promise<string> {
    if (this.#answer) throw new Error("This session waits for an answer already.");
    const answer = new Promise<string>((resolve, reject) => {
      this.#answer = resolve;
      signal.addEventListener("abort", () => reject(new Error("No longer waiting.")), { once: true });
      void this.over.then((status) => reject(new Error(`The session is over: ${status}.`)));
    });
    // Refused below before anyone awaits it.
    answer.catch(() => {});
    let said: string | undefined;
    let looking: ReturnType<typeof setInterval> | undefined;
    try {
      await this.report({ status: "waiting", waiting_for, choices: choices.length ? choices : undefined });
      this.#tell({ is: "waiting" });
      looking = setInterval(() => void this.beat(), 2000);
      said = await answer;
      return said;
    } finally {
      clearInterval(looking);
      this.#answer = undefined;
      if (!this.#ended) {
        await this.report({ status: "running" });
        this.#tell(said === undefined ? { is: "running" } : { is: "answered", answer: said });
      }
    }
  }
}
