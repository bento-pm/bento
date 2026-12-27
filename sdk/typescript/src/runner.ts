// The loop of a runner (#135, ADR-0034): claim a session of the agent, hold it while `handle` runs, report what it
// does, finish it. The caffeine and hooked runners use it, or copy it.
import type { Client } from "./client/client/index.ts";
import { addSessionSteps, claimAgentSession, finishAgentSession, holdAgentSession, proveAgentSession, reportAgentSession } from "./client/sdk.gen.ts";
import type { ClaimedSession, Proof, SessionEnd, SessionReport, SessionState, SessionStep, SessionUsage } from "./client/types.gen.ts";

/**
 * What `handle` gets: the session, its issue, the agent's settings, and how to report. Hand `session.instructions` to the
 * agent: what to do this time, on top of the issue. When there is a `session.from_branch`, check it out and go on from
 * there; `follows` says what the session before made, with its pull request.
 */
export interface RunContext extends ClaimedSession {
  /** Aborted when someone cancels the session in Bento: stop the agent. */
  signal: AbortSignal;
  steps(steps: SessionStep[], usage?: SessionUsage): Promise<void>;
  report(report: SessionReport): Promise<void>;
  /**
   * Says of each of `criteria` whether it holds, and what shows it. It shows as the agent's word. Sent again for a
   * criterion, it replaces what was said of it.
   */
  prove(evidence: Proof[]): Promise<void>;
  /**
   * Waits for a person to answer in Bento (#137): `waiting`, with what for and the `choices` they may pick (left out:
   * any text), then `running` again once they did. Rejects if the session is canceled meanwhile.
   */
  ask(waitingFor: string, choices?: string[]): Promise<string>;
}

/** How it ended. Left out: `succeeded`. A `handle` that throws fails the session with the error as its summary. */
export type Outcome = Partial<SessionEnd>;

export interface RunnerOptions {
  /** Made with `createBento` and the agent's key. */
  client: Client;
  workspace: string;
  /** This runner's name, such as the machine's. */
  name: string;
  labels?: string[];
  /** Only this session, such as the one a person picked. */
  session?: string;
  handle(run: RunContext): Promise<Outcome | void>;
}

/** Claims one session and runs it, waiting up to `wait` seconds for one. False: none came. */
export async function runOnce(options: RunnerOptions & { wait?: number }): Promise<boolean> {
  const { client, workspace: id, name, labels = [], session: only, handle, wait } = options;
  const claimed = await claimAgentSession({ client, path: { id }, body: { name, labels, session: only, wait } });
  if (claimed.status === 204 || !claimed.data) return false;
  const taken = claimed.data;
  const path = { id, session: taken.session.id };
  // Every call carries the claim: once Bento gave the session to another runner, this one's calls are refused.
  const query = { claim: taken.claim };
  const canceled = new AbortController();
  let answered: ((answer: string) => void) | undefined;
  // What every call answers: canceled, or a person's answer.
  const heard = (state: SessionState | undefined) => {
    if (state?.status === "canceled") canceled.abort();
    if (state?.answer && answered) answered(state.answer);
  };
  const hold = async () => heard((await holdAgentSession({ client, path, query })).data);
  const report = async (body: SessionReport) => heard((await reportAgentSession({ client, path, query, body })).data);
  // Three calls a lease: one may fail without losing the session.
  const every = (taken.lease_seconds * 1000) / 3;
  const timer = setInterval(() => void hold().catch(() => {}), every);
  let end: SessionEnd;
  try {
    const outcome = await handle({
      ...taken,
      signal: canceled.signal,
      steps: async (steps, usage) => {
        heard((await addSessionSteps({ client, path, query, body: { steps, usage } })).data);
      },
      report,
      prove: async (evidence) => {
        heard((await proveAgentSession({ client, path, query, body: { evidence } })).data);
      },
      ask: async (waiting_for, choices) => {
        const answer = new Promise<string>((resolve, reject) => {
          answered = resolve;
          canceled.signal.addEventListener("abort", () => reject(new Error("The session was canceled.")), { once: true });
        });
        await report({ status: "waiting", waiting_for, choices });
        // A person waits on the answer: look more often than the lease needs.
        const asking = setInterval(() => void hold().catch(() => {}), Math.min(2000, every));
        try {
          const got = await answer;
          await report({ status: "running" });
          return got;
        } finally {
          clearInterval(asking);
          answered = undefined;
        }
      },
    });
    end = { status: "succeeded", ...outcome };
  } catch (e) {
    end = { status: "failed", summary: e instanceof Error ? e.message : String(e) };
  } finally {
    clearInterval(timer);
  }
  if (!canceled.signal.aborted) await finishAgentSession({ client, path, query, body: end });
  return true;
}

/** Runs sessions one after the other until `signal` is aborted. */
export async function runAgent(options: RunnerOptions & { signal?: AbortSignal }): Promise<void> {
  while (!options.signal?.aborted) await runOnce(options);
}
