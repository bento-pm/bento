# Trust an agent's work

What stands between what an agent did and your main branch, and what each part does not tell you.

| Step | What it guarantees | What it does not |
|---|---|---|
| [Criteria](Agents#criteria) | What "done" means was written before, and an agent cannot change it. | That the list is complete. |
| [Evidence](Agents#evidence) | The run said something of each criterion, at a given commit. One given for an earlier commit says so. | That it is true: **evidence is the agent's word**. Bento runs no code. |
| CI | Your forge ran your checks on that commit. | What your checks do not cover. An agent may also change the tests: the review page marks those files. |
| [Review](Agents#review-what-an-agent-did) | A signed-in person decided, on one commit. No API key can, so no agent approves itself. An application can only if its person [let it](MCP#review-from-an-assistant), and the review names it. | That they read it well, that an assistant they let approve was not misled, or that they are not the one who launched the agent. |
| [Merge rules](Agents#merge-without-a-person) | Off until an admin turns one on. The server decides, from the diff and the CI your forge gave, and the rule signs. | That someone read it: nobody did. |
| [Merge](Forges#merge-from-bento) | Only the commit that was approved goes in. A push after the approval calls the merge off. | Merges made on the forge itself, which Bento sees only afterwards. |

Between the review and the merge, a round of changes starts all of it again: the agent goes on from its branch with your
notes, and its new commit needs its own proofs, its own CI and its own approval.

If a commit on the main branch raises a question later, [`bt why file:line`](Terminal#why-is-this-line-here) gives the merge request that brought it,
its issue, [what was decided and why](Agents#decisions), and who approved. A decision is the agent's word, as evidence is.

When you read the same green change for the tenth time: [let go, a little at a time](Let-Go).

## What to set on your forge

Bento is one more check, not a lock: whoever can push to the main branch does not need it. Protect that branch, ask for the
CI to pass, and for a second person's review where you want one. Give agents an account that can push branches and nothing
more, and give the one of `bento-git` no administrator rights.
