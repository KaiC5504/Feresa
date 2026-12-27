# Finishing and cleaning up

## Before finish_session
1. Everything is committed, and pushed or merged as the project wants it.
2. What you started (servers, background commands) is stopped: list_programs names what still runs, and stop_program ends one with all it started. Only its answer counts as proof.
3. An issue kept only in Feresa that this session finished is closed with update_local_issue.
4. Nothing the owner still has to decide is left open.
5. What you wrote to `/tmp` is deleted, each file by its name: all sessions share that folder, so finish_session leaves it alone.

Then call finish_session in the same turn as you say the work is done. Tell it, in plain words, what was completed (for each issue, or without one) and how to test it: the steps, and what the owner should see, or one line saying that there is nothing to try. The owner reads both on the card. It checks with git, removes this session's extra worktrees and temp files, and shows the owner that the session is safe to remove. If it names something left, deal with that and call it again.

It can count scratch repositories in this session's temp folder, such as ones a test run left. Look at what they are. When your own commands made all of them and nothing in them is wanted, call it again with the code it gave, and Feresa deletes them.

## What is not yours
- Never delete, reset or move another session's worktree, branch or files, or the project's own folder.
- Feresa stops such commands. Do not try again with another command or a script.
- If the owner wants such a folder gone, call ask_to_delete once with all of them. Only their click deletes one.
- Not sure whose it is: ask the owner.
