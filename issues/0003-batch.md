# 3. All or nothing

What the user wrote:

> Sometimes several changes belong together, for example when I move a customer from one list to another. `minikv <dir> batch` reads them from stdin, one on each line, written like the lines for `load` (but not `compact`), and makes all of them at once. Whatever goes wrong, a crash too, afterwards either all of them are there or none. When they are safe it prints one line, `ok N`. If something is wrong with one of the lines, nothing is changed. For example, `printf 'del old:7\nput new:7 anna\n' | minikv mydir batch` moves customer 7, and nobody ever finds them in both lists or in none.

`INTERFACE.md` has a new version with this in it.

## Questions and answers

An AI played the user and answered.

1. **Who looks at the store with two commands** may see one moment before the batch and one after it. One `scan` or `get` sees all of the batch or nothing. No new command for it.
2. **Input that breaks off.** The end of the input is the end, and a last line without a line break counts. That the program that writes the lines died in between can't be noticed.
3. **After exit code 3 or a crash** all of the batch may be there, or nothing. "Then I look, or run it again."
4. **How big may it be?** Up to 100,000,000 bytes of input with any number of lines. More is a clear error, exit code 2, and nothing is changed.
5. **How does N count?** Each line counts one, and `ok` shows the number of the last line.
6. **An empty batch** prints `ok` with the last number, and nothing changes.
7. **Wrong lines.** Exit code 2, and stderr names the first wrong line. `compact` and an empty line are wrong too.
8. **The same key more than once.** The later line counts.
9. **Meanwhile others can work**, until the input has ended.
10. **`ttl` in a batch.** All times count from the same moment, when the batch is written.

## Chosen later

* `batch` stops at the first wrong line as soon as it reads it, and doesn't wait for the end of the input.
* The lines are checked before the store is looked at. So a wrong line gives exit code 2 also if the store is damaged, and no new folder is made. An empty batch does make a new store, like `load` without lines.
* If the disk fails at the very last step of any write, the message says that either all of it is there or nothing.
