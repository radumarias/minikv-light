# 5. The same store on several computers

What the user wrote:

> One computer can break or be switched off, and then my scripts have nothing to work with. I want to run the store on three computers that all hold the same. On each one I start `minikv <dir> node ID ADDR,ADDR,ADDR`, with the same list everywhere, and my scripts send lines like `put milk 2` or `get milk` to any of them over the network. As long as more than half of the computers run and reach each other, everything works. When one of them says `ok`, the data is safe on more than half of them, so if one breaks for good, nothing is lost. One that was away catches up by itself. They must never tell me different things: what was answered with `ok` is there for everybody who asks later. For example, I send `put milk 2` to the first computer and get `ok 1`. Then I pull its plug, and a few seconds later `get milk` on one of the other two gives `value 2`.

`INTERFACE.md` has a new version with this in it.

## Questions and answers

An AI played the user and answered.

1. **A node with an empty folder while another one is away.** It waits until it has reached all the others once, if one of them remembers that it took part before. If nobody that it reaches remembers it, it takes part after a few seconds, so two of three new computers can start without the third. "I know that this is only safe for one at a time; what was answered with `ok` must never vanish without a word."
2. **Who answers.** Every node passes the lines on to the one that decides at the moment, and hands back its answer. "An answer may take some seconds while a computer is failing, as long as I get something else than `retry` within 10 seconds while more than half are there."
3. **How much and how fast?** All keys are in memory, the values only on the disk, and a node reads its whole file once when it starts. "Some hundred writes in a second from several clients together is plenty, one write should take no more than a tenth of a second when all is well."
4. **Another list later.** The list never changes for now. A node that is started with another list, other addresses or another place than before ends with exit code 3.
5. **The data of an ordinary store** can't be taken over into a group.
6. **A node whose files are damaged** ends with exit code 3. The user empties the folder and starts it again while all the others are there, and it gets everything from them.
7. **What a node says.** Nothing on stdout. On stderr one line when it is ready, and messages when something is wrong, "but not the same one many times in a second".

## Chosen later

* The nodes agree with the Raft algorithm. `src/raft.rs` says how, and what is added to it.
* The folder of a node has one file, `minikv.node`, made like `minikv.data` but with other records. Each write waits twice for the disk, so that damage can always be told from a write that was cut short.
* **N** counts the writes from 1 on, as in an ordinary store. A write that got `retry` may have a number too.
* A write that got `retry` has happened before that answer or it never will. So it can't undo a later one. Only if the connection broke without an answer, the write may still come a moment later.
* A line without a line break at the end of a connection isn't carried out, unlike in `load`, because it may have been cut. A client may close its side for sending and still gets all its answers.
* An answer takes at most about 6 seconds, and then it is `retry`. If nodes were stopped and go on, it was up to 7. After a node died, the others have a new leader after 1 to 3 seconds.
* A node takes 1000 clients at once. More are turned away, but the other nodes always get in. Of each client at most 1000 lines or 1 MB are on their way; it isn't read any further before some of them are answered.
* If a node that starts with an empty folder can't ask all the others, and those that it asks don't remember it but hold data, it says on stderr that this is safe only if the folder was never used.
* If a node finds that the others have lost writes that it knows as confirmed (because several folders were lost or replaced by older copies), it ends with exit code 3 and keeps its file. If the others have started a whole new group meanwhile, it ignores them and says so.
* `get` and `scan` end with exit code 3 while the node runs. What was confirmed is written down as confirmed within about a second, so `get` and `scan` after a stop may miss that much.
* If the file is deleted or replaced while the node runs, the node ends with exit code 3 at the next write.
* Damage in the file is found when the node starts, and later when the damaged value is read.
* On the machine where this was built, with three nodes on it: one write takes 1 to 2 milliseconds, 50 clients get 10,000 writes a second together, and a node with an empty folder fetches about 100 MB a second.

## Known limits

The review found these, and nothing was changed for them.

* A write waits for the disk four times, twice on the node that decides and then twice on another one. If each wait takes 25 ms, that makes the tenth of a second that a write may take.
* If each wait takes 250 ms or more on all nodes, the group finds too slowly who decides, or not at all. One slow node among fast ones does no harm.
* A folder belongs to its list from the first start on. If the list had a typing mistake and nothing is stored yet, the folder has to be emptied before the next start. The message doesn't say that.
* On many Linux systems the computer's own name leads to 127.0.1.1. A node with such a name in the list can't be reached by the others, so numbers like 192.168.1.10 are safer. The node only says that it waits for the others.
