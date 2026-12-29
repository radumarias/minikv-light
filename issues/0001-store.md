# 1. The store

What the user wrote:

> I need a small program that keeps keys and values on my disk: put, get, delete, list them, and read many changes from a file. It's for my own scripts. When it says `ok`, the data has to be there, also if the program is killed or the power goes a moment later. If a file is damaged, tell me. Never give me a wrong answer as if nothing had happened. `compact` makes the files small again after many changes. A hundred thousand keys should be no problem.
>
> For example, `minikv shop put milk 2` prints `ok 1`, then `minikv shop get milk` prints `2`. The exact commands are in `INTERFACE.md`.

## Questions and answers

An AI played the user and answered.

1. **A damaged file: what still works?** Nothing: every command ends with exit code 3, and nothing in the files is changed. "I'd rather have no answer than a wrong one, and I need no command to repair it for now."
2. **How often is the store checked?** The whole store at the start of every command, also `put` and `del`. A few seconds for a big store are fine.
3. **Two commands on the same store at the same time.** The second one waits for its turn (an error would be fine too). Nothing may be lost or mixed.
4. **A wrong line in `load`.** It stops there with exit code 2, and the lines before it stay done. An empty line is a wrong line too.
5. **Many lines at once in `load`** may be made safe together, as long as each is safe before its `ok` is printed, and never one in the middle is there without those before it.
6. **A last line in `load` without a line break** counts like the others.
7. **`get` and `scan` where there is no store.** No key, nothing listed, no folder made, and no message. Other files of the user in the folder are left alone.
8. **Tabs and line breaks in `scan`** are printed just as they are.

## Chosen later

* Everything is in one file in the folder, `minikv.data`. While `compact` works there is a second one, `minikv.data.unfinished`. If `compact` is stopped, the next change takes it away. `compact` needs room for what is left of the store beside the old file. If there isn't enough, it ends with exit code 3 and the old file stays as it was.
* A write that was stopped before its `ok` is there as a whole or not at all, and that is no damage. The same goes for a group of lines in `load`.
* `load` checks the whole store when it starts and whenever another command wrote in between, but not again for each line.
* `compact` keeps the permissions of the file, and its owner and group if the user who runs it may set them. Otherwise the new file belongs to that user.
* `minikv.data` is meant to be an ordinary file. If it is a link to one, `compact` puts an ordinary file in place of the link.
* If whoever reads the output of `scan` or `get` goes away early, as in `scan | head`, the program ends quietly with exit code 0. If the output can't be written for another reason, or an `ok` can't be delivered, it ends with exit code 3.
* The lock is on the folder itself, so no extra file is needed. If the folder's disk can't lock, as some network disks can't, every command ends with exit code 3.
* A damaged file is found by a 64-bit sum over all that was written. Not found is a store file that is missing as a whole, or replaced by an older copy of itself: nothing in the folder tells these from a store that is new or just older.
