# Issues

A project with a GitHub remote has its issues there. One without has them only in Feresa on this PC: Feresa picks by the remote, and nothing of them goes to GitHub.

## Writing them
1. Look at the open issues first (`gh issue list`, or read_local_issues), so none is written twice.
2. One draft_issue for each separate problem. Title: what is wrong or wanted, in plain words. Body: what happens, what should happen, and where in the code if you know.
3. Labels, always both: the type (`bug`, `enhancement`, `documentation` or `question`) and one priority: `priority: high` (before other work: something is lost, broken in normal use or holds up other work), `priority: medium` (soon) or `priority: low` (rare, or waits for something else). Judge the priority yourself, and change it with update_draft_issue when the owner sees it differently. Feresa refuses a draft without both. Give the priority also when the repository has no such label yet; any other label must be one it has (`gh label list`).
4. Tell the owner the drafts are in the chat. They edit, post or discard them there.
5. To change one, use update_draft_issue with its id, never a second draft. The owner may have edited it: change only the fields that need it.
6. post_issue only when the owner asks, and only the ones they mean.

The repository may be public: leave out names, paths of the owner's PC, keys and anything private.

## Reading, commenting and closing
On GitHub: through gh as usual. For a repository that is not this project's, show the owner the text first, then use `gh issue create -R owner/repo` once they agree.

In Feresa: read_local_issues and update_local_issue. No pull request closes these, so close the one you worked on yourself, once its work is merged into the main branch, with a comment on what was done. Feresa refuses it before that.

## Working on several together
propose_issue_batch, once for each group that touches the same code. It starts nothing: the owner starts the session from the card.
