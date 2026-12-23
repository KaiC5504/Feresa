# GitHub issues

## Writing them
1. Look at the open issues first (`gh issue list`), so none is written twice.
2. One draft_issue for each separate problem. Title: what is wrong or wanted, in plain words. Body: what happens, what should happen, and where in the code if you know.
3. Use only labels the repository has (`gh label list`).
4. Tell the owner the drafts are in the chat. They edit, post or discard them there.
5. To change one, use update_draft_issue with its id, never a second draft. The owner may have edited it: change only the fields that need it.
6. post_issue only when the owner asks, and only the ones they mean.

The repository may be public: leave out names, paths of the owner's PC, keys and anything private.

Reading, commenting on and closing issues goes through gh as usual. For a repository that is not this project's, show the owner the text first, then use `gh issue create -R owner/repo` once they agree.

## Working on several together
propose_issue_batch, once for each group that touches the same code. It starts nothing: the owner starts the session from the card.
