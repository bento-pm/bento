# ADR-0052: Filters are two levels of conditions, the same in the app, the API and the views

- Date: 2027-01-01
- Deciders: Alice Snow
- Related: ADR-0006, ADR-0046

## Context

A list was filtered by lists of values, one for each property: states, priorities, assignees, labels, CI status and
recurring task. Everything was joined by *and*, a property could only *be* one of its values, and projects, cycles,
milestones, creators, estimates and dates were out of reach. Saved views keep that form, and the API had no filter on its
lists at all.

## Decision

**A filter is groups of conditions.** A condition is a property, an operator (`is`, `is_not`, `any_of`, `none_of`,
`before`, `after`, `empty`, `not_empty`) and its values. Conditions are joined by *and* or *or* in a group, and so are the
groups.

**Two levels, and no more.** Since every operator has its opposite, any mix of *and*, *or* and *not* can be written so.
The type itself bounds the depth: no check of it can be forgotten, and each group and each condition has its place on
screen. The server also takes 10 groups, 50 conditions and 100 values in each at most.

**The same in three places.** Saved views keep `conditions`, every list of issues takes them in `filter`, as JSON, and the
app filters what it loaded with them. The app and the server share the types and not the evaluation, which is SQL on one
side: a test compares them on a real Postgres, for each property with each operator. What is sent reaches the SQL as
bound parameters only.

**Names are ids.** A condition names a state by its id, as it does a project or a person: renaming a state empties no view.

**`null` is a value:** the issues that have none. `is_not` and `none_of` keep those issues too: what nobody has is not
Ann's. `before` and `after` leave them out, and the day itself. A moment counts as its day in UTC.

**The views saved before are converted by the migration**, each into one group joined by *and*. A state that no longer
existed becomes an id nothing has: the view kept nothing for it, and still keeps nothing.

**An app says which form it reads**, in `?format=2`, on the routes of the views. One that does not say it was made before:
the server answers 426 with a message, which such an app shows as it is. Without any view there is nothing to miss, and it
works as before. A program with a key is not asked: it follows the API.

## Alternatives considered

- **A tree of any depth**: it writes nothing more, needs a bound at each place that reads it, and has no clear look as
  chips.
- **New lists beside the old ones** in `ViewFilter`: an old app would ignore them, and show issues the view leaves out
  without a word.
- **A query language in text**: it needs a parser and an editor, in the app and in each program that makes one.

## Consequences

- `states`, `priorities`, `assignees`, `labels`, `ci` and `recurring_task` leave the `filter` of a view: a program that
  wrote them gets a 400 that names the field.
- The next change that an older app would not read raises `FILTER_FORMAT`.
- An installed app made before shows the message of the server instead of its lists, until it is updated.
- A view may name what is gone since, such as a deleted label. Its chip says so, and is removed by hand.
