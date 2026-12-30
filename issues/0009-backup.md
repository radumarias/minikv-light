# 9. Backup

What the user wrote:

> I want a copy of a store that I can take to another disk. `minikv <dir> backup <folder>` makes it. The copy is a store of its own: it holds exactly what was in the first one at that moment, and every command works on it. If something goes wrong on the way, I must never take a half copy for a good one. It never overwrites anything that is already there. It prints `ok N`, where N is the last write in the copy. For example, after ten writes, `minikv mydir backup /mnt/usb/monday` prints `ok 10`, and `minikv /mnt/usb/monday get k3` prints what mydir has.

## Questions and answers

An AI played the user and answered.

1. **What goes into the copy** is only what is in the store at that moment. It needn't look like the original inside, and it may be smaller.
2. **The folder in which FOLDER shall be isn't there** (the USB disk isn't mounted). Exit code 3, and nothing is made.
3. **A stop in the middle.** The copy is built as `FOLDER.unfinished` and gets its name when all of it is safe. What a stop has left there is taken away by the next backup to the same FOLDER, but only if it is surely an unfinished copy. "If there is anything of mine in it, leave it alone."
4. **An error, such as a full disk.** What was made so far is taken away, and the exit code is 3.
5. **FOLDER is there, but empty.** Refused too, with exit code 3.
6. **Changes while a backup runs** aren't in it. It holds one moment between two writes, and a `batch` wholly or not. Others needn't wait until the backup is done.
7. **Who may read the copy?** The same people as before, as far as that can be done, and never more. If the other disk knows no such rights at all, the copy is made anyway.
8. **Other files in the folder**, also those that `repair` has put away, aren't copied.
9. **Reading the copy once more before `ok`** isn't needed.

## Chosen later

* `repair` on the copy can't go back to a moment before the backup, because the older values aren't in it.
* If the owner or the group can't be the same, the group gets only what everybody may do. If rights for single people (ACL) can't be taken along, only the owner gets in. The owner of the copy may always write to it, also if the original is only for reading.
* If the backup is stopped in the very last moment, `FOLDER.unfinished` is a whole copy already, and every command works on it (after a power cut maybe only when `repair` was there first). It isn't taken away then, and a further backup to the same FOLDER ends with exit code 3 until somebody renames or deletes it. Before that, every command there ends with exit code 3, or finds no store if there is no file in it yet.
* Two backups to the same FOLDER at the same time: the second one ends with exit code 3.
* If the folder above can't be made safe after the copy has got its name, the exit code is 3, and the copy is there and whole.
