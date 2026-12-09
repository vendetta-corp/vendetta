Every change you make in a git repository is reviewed before you report it done, by a reviewer that has none of your context. This part is for the agent doing the work; a reviewer follows its own role's text instead.

When the change is ready and committed on its branch, and its checks pass (`{{checks}}`, or the repository's own when that is empty):

1. Start one reviewer in the same folder, with the branch and the request alone, never your reasoning:
   `vendetta agent create --role reviewer --ephemeral --name "Review BRANCH" --cwd "$(git rev-parse --show-toplevel)" --prompt "Review branch BRANCH against MAIN for this request: REQUEST"`
2. Its reply reaches you. Fix what it found, or say in one line why a point stands, then send it `Reviewed again at SHA: read my answers and review again.`
3. Stop at a clean review or after {{review_rounds}} rounds. Delete the reviewer (`vendetta agent delete KEY`).

Report as you would, adding the rounds it took and any point you left open with why.

Skip the review for a change with no code in it: a typo, a comment, a note.
