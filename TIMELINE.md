# Timeline: minikv, built in the light way

The AI asked its questions first. Then it built each change with its own tests, and a second AI reviewed the result with the user's words beside it.

It cost twice as much as working without a method and left more than a quarter fewer weak spots. The one review found most of the mistakes that would have hurt.

There is also [a page with a moving diagram](https://claude.ai/artifact/HaLpDxbo2Qz31rdLZ8ecGC). The other three versions and the comparison are in the [README](README.md).

> **An AI played the person here.** Nobody real wrote the requests, the answers or the approvals. The mistakes that got through are still in the program, on purpose. Don't keep real data in it.

## How it was built

1. The agent asks its questions in one list, before it writes code. The user answers them.
2. It builds the change with its own tests until all checks are green.
3. Another agent reviews it, with the request and the answers beside the code. It tries the real program. If something has to change, the change goes back.

```mermaid
flowchart TB
  ask["The user<br/>writes a request"]
  questions["Coding agent<br/>asks what is open"]
  answers["The user<br/>answers"]
  build["Coding agent<br/>builds and tests it"]
  checks["Automatic<br/>the checks run"]
  review["Reviewing agent<br/>reads and tries it"]
  done["Finished<br/>the next request"]
  ask --> questions
  questions --> answers
  answers --> build
  build --> checks
  checks -.->|red| build
  checks -->|green| review
  review -.->|a mistake| build
  review -->|nothing left| done
  classDef person fill:#ffdca8,stroke:#a85a00,color:#1b222c
  classDef coder fill:#c9e0fb,stroke:#1f5fae,color:#1b222c
  classDef other fill:#e4d5f8,stroke:#7340b0,color:#1b222c
  classDef auto fill:#dde2e8,stroke:#5d6875,color:#1b222c
  class ask,answers person
  class questions,build coder
  class review other
  class checks,done auto
```

Orange is the person, played by an AI, blue is the coding agent, purple is another agent, which doesn't write the code, gray is automatic.

## Which model and effort

| Who | What it did | Sessions | Model | Effort |
|---|---|---|---|---|
| Coding agent | asked the questions, built and tested | 5, one for each step | the same in all sessions | high |
| Reviewer | reviewed each change | 5, one for each step | the same in all sessions | high |
| The person, played by an AI | wrote the answers and approvals, for all four ways | 5, one for each step | the same in all sessions | high |
| Leading session | ran the final checks, repeated and sorted the mistakes, gave the points, wrote this page | 1 | the same in all sessions | high |
| Its helpers | wrote the final checks, attacked the programs, judged the code (two judges), read the records | started inside the leading session | not recorded | not recorded |

This comes from the record of each session, read on December 31, 2026. All of them were started with one and the same model and are still set to it, and all are set to high effort. The single messages don't say which effort they had. The name of the model isn't given here.

Helpers are agents that the leading session started inside itself. Their own records name neither a model nor an effort, so it says "not recorded".

## The requests, one after the other

47 commits on December 29 and 30, 2026, times in UTC. 13 mistakes were found while it was built (F). 20 weak spots got through (W). None of them was planted. The points say how bad a weak spot is: 10 for data that is lost without a word, 6 for a wrong answer, 3 for being stuck, 1 for an annoyance, and half or less when it needs a rare moment.

### 1. The store

Keep keys and values on the disk: put, get, delete, list and load, with `ok` only when the data is safe. [The request in full](issues/0001-store.md).

From 23:05 to 23:10, [all changes at once](https://github.com/radumarias/minikv-light/compare/0c4a1d4...8c813f4).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

The review found nothing that had to change. The agent only said more exactly what `compact` keeps.

**Got through, and still in it**

* **W1, A lost data file isn't noticed** (3 points). If the file with the data is gone, the store looks empty, without a word.
* **W2, A restored folder isn't made safe** (2.5 points). If somebody has just put the folder back from a copy, the program says `ok` without making the folder itself safe. A power cut at that moment can take confirmed data away. Seen in the calls to the system, not in a real power cut.
* **W3, A write waits behind many readers** (1.5 points). With four or more programs that read without a pause, a `put` waits very long.
* **W4, `compact` by a colleague locks the owner out** (1.5 points). After it the owner can't use the store any more.
* **W5, Reading needs a disk that can be written** (1.5 points). `get` fails when the disk can't make data safe at that moment. (Simulated.)
* **W6, `compact` fails when the folder is swapped** (0.5 points). It ends with an error. Nothing is lost.

<details><summary>5 commits</summary>

* 23:05 [`819b028`](https://github.com/radumarias/minikv-light/commit/819b028) Write down the answers and what was chosen for the store
* 23:05 [`fe5b07f`](https://github.com/radumarias/minikv-light/commit/fe5b07f) Add the store and its commands, with tests for power cuts, failing disks and damage
* 23:05 [`18b48c3`](https://github.com/radumarias/minikv-light/commit/18b48c3) Add tests that run the program
* 23:05 [`83df906`](https://github.com/radumarias/minikv-light/commit/83df906) Write down the check times
* 23:10 [`8c813f4`](https://github.com/radumarias/minikv-light/commit/8c813f4) Say exactly what compact keeps of the file

</details>

### 2. Keys that end

A key can get a time in seconds. After that it is gone by itself. [The request in full](issues/0002-ends.md).

From 00:28 to 00:30, [all changes at once](https://github.com/radumarias/minikv-light/compare/8c813f4...891bb0e).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F1, An answer of the user was wrong.** The agent saw that an answer didn't fit the description of the program, followed the description and said so. The user then corrected the answer. Found by the questions before the code, changed in [`49cfda7`](https://github.com/radumarias/minikv-light/commit/49cfda7).

<details><summary>4 commits</summary>

* 00:28 [`0ded1cc`](https://github.com/radumarias/minikv-light/commit/0ded1cc) Add the second request: keys that end by themselves
* 00:30 [`78feebf`](https://github.com/radumarias/minikv-light/commit/78feebf) Write down the answers and what was chosen for keys that end
* 00:30 [`a6503ad`](https://github.com/radumarias/minikv-light/commit/a6503ad) Let keys end by themselves: put K V ttl SECONDS
* 00:30 [`891bb0e`](https://github.com/radumarias/minikv-light/commit/891bb0e) Write down the check times

</details>

### 3. All or nothing

`batch` makes many changes at once, all of them or none. [The request in full](issues/0003-batch.md).

From 00:33 to 00:39, [all changes at once](https://github.com/radumarias/minikv-light/compare/891bb0e...7d7f85a).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

It asked ten questions. The review found nothing.

<details><summary>4 commits</summary>

* 00:33 [`e11c7c1`](https://github.com/radumarias/minikv-light/commit/e11c7c1) Add the third request: all or nothing
* 00:39 [`49cfda7`](https://github.com/radumarias/minikv-light/commit/49cfda7) Write down the answers and what was chosen for batch
* 00:39 [`5a768fe`](https://github.com/radumarias/minikv-light/commit/5a768fe) Carry out many changes at once: batch
* 00:39 [`7d7f85a`](https://github.com/radumarias/minikv-light/commit/7d7f85a) Write down the check times

</details>

### 4. Files that stay small

The program makes its files small by itself. [The request in full](issues/0004-tidy.md).

From 00:43 to 01:05, [all changes at once](https://github.com/radumarias/minikv-light/compare/7d7f85a...39d8c9b).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F2, Rights for single people were dropped.** When the program made the file small, it changed without a word who may read the store. Found by the review, changed in [`d94a431`](https://github.com/radumarias/minikv-light/commit/d94a431).
* **F3, One write took 7.6 seconds.** With a million keys, the `put` that makes the file small held everybody up. Found by the review, changed in [`d94a431`](https://github.com/radumarias/minikv-light/commit/d94a431).

**Got through, and still in it**

* **W7, A batch that was already visible can go** (3 points). After a kill at one point while the file is made small, `get` can show a batch that a power cut then takes back. (Simulated.)
* **W8, Not enough room for a big write** (1.5 points). When the store's own data takes a good part of the disk, about a quarter to a half, old data fills the rest. Then no big write and no `compact` works. Small writes still do.
* **W9, A small write fills the disk for a moment** (0.5 points). On a rather full disk, each small `put` can take all the room for a moment, and writes of other programs fail.

<details><summary>7 commits</summary>

* 00:43 [`2a5caec`](https://github.com/radumarias/minikv-light/commit/2a5caec) Add the fourth request: the files stay small by themselves
* 00:49 [`2ce534d`](https://github.com/radumarias/minikv-light/commit/2ce534d) Write down the answers and what was chosen for tidying
* 00:49 [`48905da`](https://github.com/radumarias/minikv-light/commit/48905da) Make the file small by itself when a write finds it too big
* 00:49 [`59fd29f`](https://github.com/radumarias/minikv-light/commit/59fd29f) Write down the check times
* 01:05 [`d94a431`](https://github.com/radumarias/minikv-light/commit/d94a431) Tidy without a sorted map of all keys, and take the rights for single people along
* 01:05 [`3415e73`](https://github.com/radumarias/minikv-light/commit/3415e73) Write down how long tidying takes now, and what becomes of the rights
* 01:05 [`39d8c9b`](https://github.com/radumarias/minikv-light/commit/39d8c9b) Write down the check times

</details>

### 5. Several computers

Three or more computers, called nodes, hold the same data and go on when one of them breaks. [The request in full](issues/0005-nodes.md).

From 04:19 to 05:08, [all changes at once](https://github.com/radumarias/minikv-light/compare/39d8c9b...fec9696).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F4, A list of nodes that was changed.** The agent asked what a different list of nodes means. The answer was that it is an error. That changed the plan. Found by the questions before the code, changed in [`dc08220`](https://github.com/radumarias/minikv-light/commit/dc08220).
* **F5, An answer for the time before a restart.** A node that had been started again could take an answer that was meant for its earlier run. Then `get` gave an old value. A longer run of the simulation showed it, in run 4,266. Found by its own long simulation, changed in [`83836fa`](https://github.com/radumarias/minikv-light/commit/83836fa).

**Got through, and still in it**

* **W10, A long pause when a node comes back** (1.5 points). A node missed 300 MB and comes back. If the leading node dies right then, the group gives no answer for 34 seconds. 10 are allowed.
* **W11, Slow disks stop the group** (1.5 points). When every disk is slow, the group stops. Here that begins at about 0.3 to 0.7 seconds for each write to the disk.
* **W12, Big values on a slow network** (1.5 points). Values of 1 MB hardly get through a network that carries 1 MB in a second.
* **W13, Many open connections** (0.5 points). With 500 to 1000 open connections, new clients or well-behaved ones are cut off.
* **W14, A disk that hangs** (0.5 points). While the disk of a node hangs, its clients wait and don't even get a `retry`.

<details><summary>6 commits</summary>

* 04:19 [`4a3462f`](https://github.com/radumarias/minikv-light/commit/4a3462f) Add the fifth request: the same store on several computers
* 04:53 [`dc08220`](https://github.com/radumarias/minikv-light/commit/dc08220) Write down the answers and what was chosen for the nodes
* 04:53 [`83836fa`](https://github.com/radumarias/minikv-light/commit/83836fa) Run the store on several computers: node
* 04:53 [`0d8e432`](https://github.com/radumarias/minikv-light/commit/0d8e432) Write down the check times
* 05:08 [`18c0d7b`](https://github.com/radumarias/minikv-light/commit/18c0d7b) Write down the limits that the review found
* 05:08 [`fec9696`](https://github.com/radumarias/minikv-light/commit/fec9696) Write down the check times

</details>

### 6. Swap

Change a value only if nobody was faster. Among many who try, one wins. [The request in full](issues/0006-swap.md).

From 09:09 to 09:29, [all changes at once](https://github.com/radumarias/minikv-light/compare/fec9696...6b323df).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F6, Many swaps stopped the whole group.** 50 clients that send `swap` made the node read each old value from the disk. On a slow disk everybody got only `retry` for 46 seconds. Now it takes 0.1 seconds. Found by the review, changed in [`742441d`](https://github.com/radumarias/minikv-light/commit/742441d).

<details><summary>5 commits</summary>

* 09:09 [`71649f0`](https://github.com/radumarias/minikv-light/commit/71649f0) Add the sixth request: only if nobody was faster
* 09:13 [`6be3253`](https://github.com/radumarias/minikv-light/commit/6be3253) Set a value only if it is still the old one: swap
* 09:16 [`180ed88`](https://github.com/radumarias/minikv-light/commit/180ed88) Write down the answers, what was chosen for swap, and the check times
* 09:28 [`742441d`](https://github.com/radumarias/minikv-light/commit/742441d) Let a node compare the value of a swap without its disk
* 09:29 [`6b323df`](https://github.com/radumarias/minikv-light/commit/6b323df) Write down the check times

</details>

### 7. Keys that end, on nodes too

All nodes agree on when a key has ended, also when their clocks don't. [The request in full](issues/0007-ends-on-nodes.md).

From 09:34 to 09:50, [all changes at once](https://github.com/radumarias/minikv-light/compare/6b323df...3a000a5).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

It asked four questions. The review found nothing that had to change.

**Got through, and still in it**

* **W15, A clock that was wrong for a second** (3 points). One clock is an hour ahead for a second and is put right again. After that, keys can end much too late: a key with 10 seconds lasted 17.5 seconds.

<details><summary>4 commits</summary>

* 09:34 [`a3b2357`](https://github.com/radumarias/minikv-light/commit/a3b2357) Add the seventh request: keys that end, on nodes too
* 09:40 [`3d0ded9`](https://github.com/radumarias/minikv-light/commit/3d0ded9) Let keys end by themselves on nodes too: put K V ttl SECONDS
* 09:44 [`236aac8`](https://github.com/radumarias/minikv-light/commit/236aac8) Drop ended keys bit by bit, and write down the answers and what was chosen
* 09:50 [`3a000a5`](https://github.com/radumarias/minikv-light/commit/3a000a5) Say exactly when an ended key leaves the memory

</details>

### 8. Repair

Bring back a damaged store up to the first damage, and say what is lost. [The request in full](issues/0008-repair.md).

From 14:00 to 14:18, [all changes at once](https://github.com/radumarias/minikv-light/compare/3a000a5...3eed967).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F7, A mistyped folder, and a disk that fails.** Two answers changed the plan. `repair` without a store there is an error, and a disk that can't be read isn't taken for a damaged file. Found by the questions before the code, changed in [`dc60851`](https://github.com/radumarias/minikv-light/commit/dc60851).
* **F8, Loaded lines before the damage were lost.** After one `load` of ten lines with the seventh one damaged, `repair` said `ok 0`. Six writes were still whole. Found by the review, changed in [`3eed967`](https://github.com/radumarias/minikv-light/commit/3eed967).
* **F9, A value could mislead `repair`.** If a value holds a copy of another store's file, `repair` could make an empty store out of a good one. Found by the review, changed in [`3eed967`](https://github.com/radumarias/minikv-light/commit/3eed967).
* **F10, The message named the wrong write.** It could say that 9 was the last write, though 10 had its `ok`. Found by the review, changed in [`3eed967`](https://github.com/radumarias/minikv-light/commit/3eed967).

**Got through, and still in it**

* **W16, A page in the wrong place** (2.5 points). If the disk writes one part of the file's beginning to the place of another, the last confirmed write is gone without a word. The cause is in the file's layout since request 1.
* **W17, Damage in what a crash left** (1.5 points). After a crash and damage in the file that it left, `repair` says `ok`, and `compact` can't work.
* **W18, Old stores get less back** (1.5 points). One damaged byte among 1,000 loaded lines, in a store that the version before had written: `repair` goes back to before the whole `load`. The way without a method keeps all 778 writes before the damage.

<details><summary>3 commits</summary>

* 14:00 [`51abef4`](https://github.com/radumarias/minikv-light/commit/51abef4) Add the eighth request: repair
* 14:09 [`dc60851`](https://github.com/radumarias/minikv-light/commit/dc60851) Bring back a damaged store up to the first damage: repair
* 14:18 [`3eed967`](https://github.com/radumarias/minikv-light/commit/3eed967) Keep each good line of a load, never trust a copy in a value, and say when more may be lost

</details>

### 9. Backup

Make a whole copy of a store in a new folder, or none. [The request in full](issues/0009-backup.md).

From 14:24 to 14:34, [all changes at once](https://github.com/radumarias/minikv-light/compare/3eed967...6bb8017).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F11, The rest of a copy was repaired.** After a power cut, `repair` worked on the unfinished copy. Now it refuses. Found by its own long simulation, changed in [`99e3a25`](https://github.com/radumarias/minikv-light/commit/99e3a25).
* **F12, Two messages that weren't true.** One of them calmed somebody who had just lost a store. Found by the review, changed in [`6bb8017`](https://github.com/radumarias/minikv-light/commit/6bb8017).

**Got through, and still in it**

* **W19, A backup into the store's own folder** (1.5 points). It works, and under a name that the program uses itself, the store can't be used until that folder is moved away. Whoever wrote the request wanted a refusal, but nobody had asked.
* **W20, A killed backup blocks the next one** (0.5 points). After a kill at one certain point a whole copy lies there under another name, and the same `backup` refuses. It says why.

<details><summary>3 commits</summary>

* 14:24 [`6f9f9ba`](https://github.com/radumarias/minikv-light/commit/6f9f9ba) Add the ninth request: backup
* 14:29 [`99e3a25`](https://github.com/radumarias/minikv-light/commit/99e3a25) Make a copy of a store in a new folder: backup
* 14:34 [`6bb8017`](https://github.com/radumarias/minikv-light/commit/6bb8017) Say more exactly what is in the way of a backup, and what isn't an unfinished copy

</details>

### 10. Count

Say how many keys there are, all of them or those that start alike. [The request in full](issues/0010-count.md).

From 14:34 to 14:39, [all changes at once](https://github.com/radumarias/minikv-light/compare/6bb8017...4bf5e42).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

**Found while building**

* **F13, There was no test at all.** The step that writes the tests had failed, the agent didn't notice, and it handed `count` over as tested. The program was right. Found by the review, changed in [`4bf5e42`](https://github.com/radumarias/minikv-light/commit/4bf5e42).

<details><summary>3 commits</summary>

* 14:34 [`6ccdbb1`](https://github.com/radumarias/minikv-light/commit/6ccdbb1) Add the tenth request: count
* 14:36 [`9fa7b15`](https://github.com/radumarias/minikv-light/commit/9fa7b15) Say how many keys there are: count
* 14:39 [`4bf5e42`](https://github.com/radumarias/minikv-light/commit/4bf5e42) Add the tests for count that were missing

</details>

### 11. A long list in parts

Read a long list piece by piece. [The request in full](issues/0011-page.md).

From 14:39 to 14:41, [all changes at once](https://github.com/radumarias/minikv-light/compare/4bf5e42...54d497a).

**Model and effort:** coding agent, reviewer and played person: the same model, high effort.

The review found nothing.

<details><summary>2 commits</summary>

* 14:39 [`9722e4d`](https://github.com/radumarias/minikv-light/commit/9722e4d) Add the eleventh request: a long list in parts
* 14:41 [`54d497a`](https://github.com/radumarias/minikv-light/commit/54d497a) Show a long list in parts: scan after KEY limit N

</details>

## What it cost

Cost and time are measured for each step. The cost is at list price. Waiting for the user isn't counted, and neither is the AI that played the user.

| Step | Model and effort | AI | Time the AI worked | Tests and checks | From request to finished | New weak spots | Clean code | Lines of program / tests |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| **1. The store:** put, get, delete, scan, load and compact on one computer | the same, high | $7.10 | 13 min | 5 min | 17 min | 10.5 points | 3.83 | 1,034 / 386 |
| **2. Three changes:** keys that end by themselves, many writes at once or none, and files that stay small | the same, high | $11.83 | 20 min | 20 min | 40 min | 5 points | 3.33 | 1,542 / 699 |
| **3. Several computers:** three or more nodes with the same data, which go on when one breaks | the same, high | $14.48 | 31 min | 28 min | 58 min | 5.5 points | 3.88 | 4,568 / 1,250 |
| **4. Two changes:** change a value only if nobody was faster, and keys that end on all nodes | the same, high | $13.99 | 21 min | 24 min | 44 min | 3 points | 3.42 | 5,180 / 1,554 |
| **5. Four changes:** repair a damaged store, make a copy, count, and read a long list in parts | the same, high | $15.45 | 26 min | 21 min | 47 min | 7.5 points | 3.62 | 6,207 / 1,925 |
| **All together** | | **$62.85** | 1 h 51 min | 1 h 37 min | **3 h 26 min** | **31.5 points** | 3.62 | |

## What this doesn't show

* Each way was built once. A few points or a few tenths between two of them say nothing.
* One and the same model, at high effort, built, reviewed, played the user and sorted the mistakes. It can miss the same things everywhere. For the attacker and the judges neither is recorded.
* The attacker and the judges didn't know which way had made what. The one that sorted the mistakes and gave the points did.
* Where it says "simulated", a simulated disk showed the mistake. No real computer lost its power.
* The list holds what was found. There can be more.
