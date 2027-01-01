# Issues

A project with a GitHub remote has its issues there. One without has them only in Feresa on this PC: Feresa picks by the remote, and nothing of them goes to GitHub.

## Fix it or file it
Fix what you come across now, as part of your work, when it is in the part you are changing, can happen in normal use and is small. That holds also when neither the owner nor the issue named it: a fix that leaves a gap beside it is not finished. Example: you make a delete cover both devices, and its "Also delete branch" still misses one of them.

File it only when one of these is true, and say which in `left_because`, with the facts in `why_not_now`:
- other_part: it is outside what this session changes
- big: the fix alone is more work than the whole task you were given, or two tries at it failed
- owner_decides: it needs the owner's choice, such as a look
- waits: for something that is not there yet, such as a device or another issue
- rare_but_serious: it is rare, and could lose data, open a security hole, charge wrongly or not be undone; its priority goes by that harm

Any other rare case is one line in your report and no issue. Feresa refuses an issue you found yourself without these two, and writes your `why_not_now` under it, where the owner reads it and, in a public repository, everybody else. That the issue you work on did not name it is no reason.

## Writing them
1. Look at the open issues first (`gh issue list`, or read_local_issues), so none is written twice.
2. One draft_issue for each separate problem. Title: one category in square brackets, then what is wrong or wanted in plain words, as in `[BUG] The list jumps to the top`. Body: what happens, what should happen, and where in the code if you know.
3. Labels, always one priority: `priority: high`, `priority: medium` or `priority: low`. Judge the priority yourself, by "Priority" below, and change it with update_draft_issue when the owner sees it differently. Feresa sets the label of the title's category itself (`bug`, `performance`, `feature`, `improvement`, `design`, `security`, `tests`, `documentation` or `question`), so the two always match: to change it, change the title. It refuses a draft without a category and a priority, and `priority: low` without a reason for it: what makes it truly rare, and then Feresa labels it `rare` (one you found yourself also needs `rare_but_serious`), or what it waits for. It gives these labels also when the repository does not have them yet; any other label must be one it has (`gh label list`).
4. Say in the call who brought it up. What you found yourself and may not fix now, a bug or an improvement, Feresa posts at once, so do not ask first; only in a repository the owner cannot write to does it stay a draft. What the owner told you of or asked you to write up stays a draft.
5. Tell the owner the numbers of the posted ones, and that the drafts are in the chat, where they edit, post or discard them. If the answer says one was not posted, say so and why.
6. To change a draft, use update_draft_issue with its id, never a second draft. The owner may have edited it: change only the fields that need it.
7. post_issue only when the owner asks, and only the ones they mean.

The repository may be public, and nobody reads what you found yourself before it is posted: leave out names, paths of the owner's PC, keys and anything private.

## Reading, commenting and closing
On GitHub: read with read_issue, comment and close through gh. An open issue that turns out to be fixed already: close it with a comment on what fixed it. Another title or priority for a posted one, or whether it is rare: change_issue, which keeps the labels matching. For a repository that is not this project's, show the owner the text first, then use `gh issue create -R owner/repo` once they agree.

In Feresa: read_local_issues and update_local_issue. No pull request closes these, so close the one you worked on yourself, once its work is merged into the main branch, with a comment on what was done. Feresa refuses it before that.

## Working on several together
propose_issue_batch, once for each group that touches the same code. It starts nothing: the owner starts the session from the card.
