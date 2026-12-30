# 10. Count

What the user wrote:

> I want to know how many things are in a store without printing them all. `minikv <dir> count` prints the number. `minikv <dir> count PREFIX` counts only the keys that start with PREFIX. For example, with milk, milkshake and eggs in the store, `count` prints 3 and `count milk` prints 2.

## Questions and answers

An AI played the user and answered.

1. **There is nothing to count,** also where there is no store or no folder: `0` with exit code 0, and nothing is made.
2. **An empty PREFIX** counts all keys.
3. **A PREFIX that is longer than a key may be:** `0`. "No key starts with it, so that is the true number."
