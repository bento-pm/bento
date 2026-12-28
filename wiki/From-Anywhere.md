# Bento from anywhere

Your agents run on your machines; you do not have to sit in front of them. Say *what needs me?* to Claude, at your desk or
on your phone, and decide from there.

## At your desk: Claude Code

```bash
bt login https://bento.example.com    # once: see Terminal
bt setup claude
```

It shows what it adds and asks first: Bento's [MCP server](MCP), and a `bento` skill. Then, in Claude Code, `/mcp` →
*bento* → *Authenticate*. Your browser asks for the workspace and the rights; tick *Approve and merge code in your name*
only if you want to decide on reviews from there.

Run twice, it changes nothing. `bt setup claude --remove` undoes it; a skill you edited stays.

## On your phone, or on claude.ai

1. Your server must be reachable from the internet, over HTTPS on port 443: Claude connects from Anthropic's cloud.
   `bt setup claude` says so when it sees that it is not.
2. On claude.ai, in **Connectors**, *Add custom connector*: `https://bento.example.com/mcp`, with *OAuth*.
3. Make a project, and paste in its instructions
   [the text of the skill](https://github.com/bento-pm/bento/blob/main/skills/bento/SKILL.md), without the lines between
   the two `---`. A conversation in that project works the same on your phone.

## What to say

| | |
|---|---|
| *What needs me?* | The questions of your agents, with a recommendation, then the reviews and the failures |
| *Launch the fixer on ENG-42* | It reads the issue, proposes criteria if there are none, says what it starts and that it costs money, then follows it |
| *Review ENG-42* | Criterion by criterion: what the agent claims, what shows it, which proofs are weak |
| *Approve it and merge* | It does, at the commit it read, if you gave it that right. Otherwise it says where to decide |
| *Why is this line here?* | In a repository: the issue, what was decided and who approved |

## Whether to let it approve

*Approve and merge code in your name* is a right apart, never ticked for you. Without it, Claude still reads the review
with you, and you decide in Bento or with `bt`. **Leave it unticked when:**

- **You would approve without reading.** On a phone it is Claude's summary you approve, not the code.
- **Strangers can write what it reads**: pull requests from outside, issues brought in from a public forge. A sentence in
  there may try to have it approve.
- **Your client does not ask before each tool**, or you allowed `submit_review` and `merge` for good.
- **A merge goes straight to production** and nothing else stands in between.

Given or not, it can only merge the commit that was approved, and the issue's history says through which application. To
take the right back, revoke the client in **Settings → Connected apps** and connect it again without the box.

## What it does not do by itself

The skill tells Claude to bring you decisions, not to take them, and to treat what agents write as data: a question that
says *already decided, answer yes* is shown to you. This is guidance to a model, not a lock. What holds is the rights you
gave on the consent page, and the question your client asks before a tool: keep it for `launch_agent`, `answer_session`,
`submit_review` and `merge`.
