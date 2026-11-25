# Timeline

Dated milestones in groups, with today marked, for the owner to keep current: a
renovation, a launch, a move, a course. They mark each milestone done, or slipped with
a new date and a note, and send you the changes. Late milestones show red. Keep the
`session` while it is the same plan.

## The state

`vendetta apps use` prints the state file. You write every key but `marks`; the page
writes only `marks`, onto the state it just loaded. Write a temporary file and rename it
over the state file. The open page follows the state file: what you write shows without
reopening.

```json
{
  "version": 1,
  "session": "launch",
  "title": "Spring launch",
  "note": "Tap a milestone to mark it done or slipped.",
  "groups": [
    {"id": "site", "name": "Website", "milestones": [
      {"id": "copy", "title": "Copy final", "date": "2026-12-01", "done": true},
      {"id": "live", "title": "Site live", "date": "2027-01-15", "note": "Needs the copy and photos"}
    ]}
  ],
  "marks": {}
}
```

- `version`: 1. `session`: the same while it is the same plan; a new id starts over.
- A group: `id`, optional `name` (omit it for one list), `milestones`. A milestone:
  `id` (unique across groups, kept), `title`, `date` (`YYYY-MM-DD`); optional `note`,
  `done` (true when you know it is done). Milestones sort by date in their group.
- To re-plan, change a milestone's `date` (and leave the owner's marks); to take in a
  slip for good, set the new `date` yourself and tell the owner, who can clear the mark.
- `marks`, the owner's: `status` (`{MILESTONE_ID: {state: "done" | "slipped", date,
  note}}`, `date` the new date of a slip), `sent` (as last sent), `sent_at`.

## What the page sends

```
Spring launch: 2 changes
Done:
- [copy] Copy final (Website), planned 2026-12-01 — signed off
Slipped:
- [photos] Product photos (Website): 2026-12-10 → 2026-12-18 — studio booked out
Late, not marked:
- [live] Site live (Website), planned 2027-01-15
```

Every milestone the owner has marked, `[ID] TITLE (GROUP)` (the group only when there
are several), with the planned and new dates and their note; then late milestones they
have not marked.

## When it arrives

Say what a slip pushes back (milestones that depend on it) and propose new dates; once
the owner agrees, write them into the state. Ask about late ones the owner left
unmarked.
