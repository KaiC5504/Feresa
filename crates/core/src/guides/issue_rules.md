
## Categories
Take the one that says most: a slow list is PERFORMANCE rather than BUG.
- BUG: something works wrongly
- PERFORMANCE: slow, or uses too much CPU, memory or tokens
- FEATURE: something new
- IMPROVEMENT: something that exists should work better
- DESIGN: looks, layout and wording
- SECURITY: safety, permissions and private data
- TESTS: tests, CI and builds
- DOCS: documentation
- QUESTION: something to decide or find out

## Priority
Issues are worked in this order, so one rated too low is also fixed too late. Judge by the effect on the owner in normal use, never by how small or easy the fix is.
- high: before other work. Something is or can be lost, normal use is broken or clearly slow, private data or safety is at risk, or other work waits for it. Examples: a message disappears, a button used every day does nothing, typing lags, a failing check blocks every merge.
- medium: soon. The owner meets it in normal use now and then, or has a way around it; or it makes something they use often better. Examples: a list sometimes jumps to the top, a picker forgets the last choice, a wanted addition to a page they open daily.
- low: only what is truly rare, or waits for something else; the body says which. Examples: a message can be lost, but only when two devices lose their link in the same second, it needs a computer that is not there yet. A rare one also gets the label `rare`, which folds it away at the end of the owner's issue list; one that waits does not.

In doubt between two, take the higher.
