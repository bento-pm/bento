# Let go, a little at a time

Reading every change of an agent does not last: the tenth green one of the week teaches you nothing, and approving without
reading becomes a habit. This page goes from reading everything to letting some of it merge alone, in an order where each
step can be undone. Stay on a step as long as you like: most work should never leave the second one.

First, read what each check [does and does not guarantee](Trust), and protect your main branch on the forge.

## 1. Put a ceiling on what can go wrong

Before you look away, limit the cost of an accident. On the team's settings, or on the workspace's **AI** page, set a
[budget](Agents#budgets): per session, per month, and how many sessions run at once. Start low: a limit that was too low
says so on the issue, and you raise it.

The cost is what the runner reports. Turn on **Only agents that say their cost**, or a runner that says nothing has no
limit.

## 2. Read everything, for a few weeks

Give each issue its [criteria](Agents#criteria), and decide on each merge request on its [review
page](Agents#review-what-an-agent-did). Send work back rather than correct it yourself: the figures of the next step come from what you
decide here.

Put a label on the kinds of work that come back: `docs`, `dependencies`, `typo`. An agent is good at a kind of work, not in
general.

## 3. Look at the figures

The team's **Insights** page shows [what became of the work](Agents#which-agent-does-what-well), by agent and by label. For a
kind of work you may stop reading, look for:

- **enough of it**: under 10 finished issues, Bento shows no percentage, and you should not make one up;
- **approved at the first review**, nearly always;
- **no revert** in the last 90 days;
- **small changes** that all touch the same places: a rule is written with paths.

If you sent one back for something the CI did not see, the CI is what to improve first.

## 4. Write one rule, and let it watch

Under **Settings → Merge rules**, [write a rule](Agents#merge-without-a-person) for that kind of work alone: one agent, one
label, narrow paths, few lines. `docs/**` and 50 lines is a good first one.

It merges nothing yet. Beside each of your reviews, it says what it would have done, and why it leaves one to you. Go on
reading as before. Reading less now would make it agree with a habit rather than with you.

Under **Always a person**, add the paths no rule may ever touch: payments, permissions, what deploys.

## 5. Turn it on, and keep looking

Once you decided on 20 commits it would have approved, the settings say how often you agreed. Each disagreement is a reason
to narrow the rule rather than to turn it on; a rule you change starts its 20 again. No figure turns it on for you: an admin
does.

From then on:

- read a few of its merges each week: they are signed with the name of the rule, never with a person's;
- look at the reverts on **Insights**, and narrow the rule after one;
- write the next rule from step 3, for another kind of work. Do not widen this one.

## When to take it back

- **One rule**: turn it off, on the same page. It stops at once, and starts again from its dry run.
- **All of them**: **Stop all the rules**. A merge being sent to the forge at that very moment still goes through.
- **One session**: **Cancel** on its issue, or `bt stop ENG-42`.

Take it back without waiting to understand why when a revert surprises you, when the agent, its model or its prompt
changes, or when your CI loses a check: the figures were about what came before.

## What should not leave your hands

What cannot be undone by a revert, such as a migration or a release. What strangers can write, as an issue brought in from a
public forge. What nobody else will read for months. The rule may be right each time, and there would still be nobody who
knows the code.
