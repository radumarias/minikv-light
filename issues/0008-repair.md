# 8. Repair

What the user wrote:

> When a store is damaged, every command refuses to work, and I'm stuck. I want `minikv <dir> repair`. It keeps every write up to the first one that can't be read any more, and after that the store works again. It prints `ok N`, where N is the last write that it kept. It must never destroy anything: the damaged files stay in the folder, under other names. On a store that is fine it changes nothing and prints `ok` with the last number too. For example, ten writes, and then the seventh gets damaged on the disk: `repair` prints `ok 6`, and `get` and `put` work again.

## Questions and answers

An AI played the user and answered.

1. **Only the mark that the program writes behind each write is damaged.** That counts as damage to the write: `ok 6` if it is the mark of the seventh. "When something in the middle can't be read, I'd rather have the good writes before it than guesses." If all writes are there and only something beside them is damaged, all are kept.
2. **What it says.** Only `ok N` on stdout. A line on stderr says what was lost.
3. **The names of the damaged files** are `minikv.data.damaged-1`, `-2` and so on. A second repair never overwrites what the first one put away, and no other command touches these files. They don't count as part of the store.
4. **Not even the first write can be read, and the store was never made small.** `ok 0`, and an empty store that works.
5. **No folder, or no store in it.** Exit code 3, and nothing is made.
6. **The disk itself fails.** Exit code 3, and everything stays as it was.
7. **A write that was stopped before its `ok`** is kept if all of it is there and nothing tells any more whether it was confirmed. "One that had its `ok` must never vanish without a word."
8. **No room for the new file beside the old one.** Exit code 3, and all is as before.
9. **What a stopped `compact` has left over** gets such a name too, because the next write would delete it.

## Chosen later

* What `compact` or a write that tidied has left is one thing: if there is damage in it, there is no moment that can be brought back for sure, also if some of its values can still be read. Exit code 3, and nothing is changed.
* The repaired file holds the same writes one by one as the old one did, and isn't made small. So if it is damaged again, `repair` can go back to any of them again. The next write makes it small if it is too big.
* A new store file says twice at its start where the single writes begin, so that this is known also if the first of them are gone. An older copy of the program says that such a file is damaged (exit code 3), and changes nothing. Files from before work without a step by hand, and get this when they are made small the next time. Until then `repair` finds it only in the first two writes behind that place. If the damage goes over both, or if it hits the first one so that its length is gone, `repair` ends with exit code 3.
* Each line of a `load` is a write of its own for `repair`, also if many of them were made safe together. If only the mark behind such lines is damaged, all of them are kept. The file says now which lines were together in a `load`. What was written before there was a `repair` doesn't say it, so there such lines are kept or dropped together, like a `batch`.
* The number of the last write stands in two places that take turns. If one of them is damaged too, the line on stderr says "at least", because there may have been one more.
* If `repair` is stopped at the wrong moment, `minikv.data` and `minikv.data.damaged-1` are one file with two names. Whoever then copies a backup over `minikv.data`, instead of calling `repair` again, writes over both. Deleting `minikv.data` first helps.
* If the disk can't give a file two names, `repair` puts a copy of the damaged file away. That needs room for all of it.
* If `repair` is stopped, a file `minikv.data.repairing` may be left. The next `repair`, or the next write, takes it away. The damaged file may have its second name already then.
* If `minikv.data` is a link, the link gets the other name, and the file that it leads to stays where it is.
* `repair` reads the damaged file to its end, but it notices only the first damage. The line on stderr names the last write if the file still says which one that was.
