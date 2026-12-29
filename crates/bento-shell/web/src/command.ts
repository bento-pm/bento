// `bento` in the guest: its only way to Bento. The page makes the calls, so its token never enters the guest.
import type { ClaimedSession } from "./api/types.gen.ts";
import type { Run } from "./run.ts";

const USAGE = `Usage:
  bento issue                       The issue of this session, in Markdown
  bento step <kind> <text>          Say what you are doing: message, tool, error…
  bento wait <question> [choice…]   Ask in Bento, wait for the answer and print it
  bento finish <succeeded|failed> [--pr <address>] [--branch <name>] <summary>
`;

export function issueText({ session, issue, criteria = [], follows }: ClaimedSession): string {
  const parts = [`# ${issue.identifier}: ${issue.title}`];
  if (issue.description?.trim()) parts.push(issue.description.trim());
  if (criteria.length) parts.push(`## Done when\n\n${criteria.map((one) => `- ${one.text}`).join("\n")}`);
  if (session.instructions?.trim()) parts.push(`## This time\n\n${session.instructions.trim()}`);
  if (follows) {
    const made = [follows.summary, follows.branch && `Branch: ${follows.branch}`, follows.pull_request && `Pull request: ${follows.pull_request}`];
    parts.push(`## Before this session\n\n${made.filter(Boolean).join("\n\n") || "Nothing was said."}`);
  }
  return `${parts.join("\n\n")}\n`;
}

/** What it prints. Throws what goes to stderr, with the status 1. */
export async function bento(args: readonly string[], run: Pick<Run, "claimed" | "step" | "ask" | "finish">, signal: AbortSignal): Promise<string> {
  const [name, first, ...rest] = args;
  switch (name) {
    case "issue":
      return issueText(run.claimed);
    case "step":
      if (!first || !rest.length) break;
      await run.step({ kind: first, text: rest.join(" ") });
      return "";
    case "wait":
      if (!first) break;
      return `${await run.ask(first, rest, signal)}\n`;
    case "finish": {
      if (first !== "succeeded" && first !== "failed") break;
      const made: Record<string, string> = {};
      while (rest[0] === "--pr" || rest[0] === "--branch") {
        const [option, value] = rest.splice(0, 2);
        if (!value) throw new Error(USAGE);
        made[option as string] = value;
      }
      if (!rest.length) break;
      await run.finish({ status: first, summary: rest.join(" "), pull_request: made["--pr"], branch: made["--branch"] });
      return "";
    }
    case "help":
    case "--help":
      return USAGE;
  }
  throw new Error(USAGE);
}
