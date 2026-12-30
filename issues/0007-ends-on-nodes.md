# 7. Keys that end, on nodes too

What the user wrote:

> With a single store I can write `put session anna ttl 1800`, and the key ends by itself after 1800 seconds. A running node answers `error` to that line. From now on a node should take it, with the same meaning. It doesn't matter whether a node was restarted or another one does the work by then: the key ends when it should, for everybody. The clocks of my computers are never exactly the same, and still the nodes must never tell me different things. And `swap` goes along with it: a key that has ended is not there any more. For example, after `put lock anna ttl 30`, `swap lock anna bert` gives `ok` within the 30 seconds and `no` afterwards, whichever node I ask.

## Questions and answers

An AI played the user and answered.

1. **A clock that is very wrong.** The node that decides goes by the clock of its own computer, and nobody gets a message if that one is wrong by hours. Keys may then end much too early or too late. "That is my problem. But the nodes must still agree about what is stored, and what was gone stays gone."
2. **The first answer that a key has ended is a write.** The first `get` or `swap` that finds a key ended takes as long as a `put`, the later ones are as quick as any `get`. As long as nobody asks, nothing happens on the disks. N doesn't change.
3. **`get` and `scan` in the folder of a stopped node** also leave out what has ended by the clock of this computer.
4. **When all nodes were off,** the time has gone on.

## Chosen later

* The nodes agree on the time as they agree on the writes: the leader puts it into the log, and a key has ended when the log says that it is late enough. So a key ends at one place in the order of all writes, and no clock and no restart can bring it back.
* The time of the group never goes back. If the clock of the node that decides is behind it, the group goes on counting from the latest time that was written down. So after a clock was some hours ahead for a while and is right again, a new key still lasts as long as it should while the nodes run. If all nodes are off then, the time may stand still for them until the clocks have reached it.
* If the clocks differ by a few seconds, keys mostly end by the one that is furthest ahead, so rather too early than too late.
* A key with an end is a new kind of record in `minikv.node`, and so is the time. A folder from before works without a step by hand. An older copy of the program says that a folder with such records is damaged (exit code 3), and changes nothing.
* A key that has ended stays in the memory of a node until the group writes down a later time: with the next `put` that has a time, or when a `get` or a `swap` finds that a key has ended. From then on a few go with each write, so that nobody has to wait when millions end at once. The file keeps them for now, like all that is old.
