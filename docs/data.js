window.MINIKV = {
 "repo": "https://github.com/radumarias/minikv-light",
 "setup": {
  "rows": [
   [
    "Coding agent",
    "asked the questions, built and tested",
    "5, one for each step",
    "the same in all sessions",
    "high"
   ],
   [
    "Reviewer",
    "reviewed each change",
    "5, one for each step",
    "the same in all sessions",
    "high"
   ],
   [
    "The person, played by an AI",
    "wrote the answers and approvals, for all four ways",
    "5, one for each step",
    "the same in all sessions",
    "high"
   ],
   [
    "Leading session",
    "ran the final checks, repeated and sorted the mistakes, gave the points, wrote this page",
    "1",
    "the same in all sessions",
    "high"
   ],
   [
    "Its helpers",
    "wrote the final checks, attacked the programs, judged the code (two judges), read the records",
    "started inside the leading session",
    "not recorded",
    "not recorded"
   ]
  ],
  "line": "coding agent, reviewer and played person: the same model, high effort",
  "same": "the same, high"
 },
 "i": 1,
 "open": 8,
 "roles": false,
 "own_commits": 47,
 "requests": [
  {
   "n": 1,
   "step": 1,
   "title": "The store",
   "what": "Keep keys and values on the disk: put, get, delete, list and load, with `ok` only when the data is safe.",
   "issue": "0001-store.md",
   "links": [],
   "note": "The review found nothing that had to change. The agent only said more exactly what `compact` keeps.",
   "found": [],
   "missed": [
    {
     "id": "W1",
     "title": "A lost data file isn't noticed",
     "text": "If the file with the data is gone, the store looks empty, without a word.",
     "points": 3,
     "step": 1
    },
    {
     "id": "W2",
     "title": "A restored folder isn't made safe",
     "text": "If somebody has just put the folder back from a copy, the program says `ok` without making the folder itself safe. A power cut at that moment can take confirmed data away. Seen in the calls to the system, not in a real power cut.",
     "points": 2.5,
     "step": 1
    },
    {
     "id": "W3",
     "title": "A write waits behind many readers",
     "text": "With four or more programs that read without a pause, a `put` waits very long.",
     "points": 1.5,
     "step": 1
    },
    {
     "id": "W4",
     "title": "`compact` by a colleague locks the owner out",
     "text": "After it the owner can't use the store any more.",
     "points": 1.5,
     "step": 1
    },
    {
     "id": "W5",
     "title": "Reading needs a disk that can be written",
     "text": "`get` fails when the disk can't make data safe at that moment. (Simulated.)",
     "points": 1.5,
     "step": 1
    },
    {
     "id": "W6",
     "title": "`compact` fails when the folder is swapped",
     "text": "It ends with an error. Nothing is lost.",
     "points": 0.5,
     "step": 1
    }
   ],
   "before": "0c4a1d4",
   "commits": [
    {
     "hash": "819b028",
     "at": "29 23:05",
     "subject": "Write down the answers and what was chosen for the store",
     "role": "coder"
    },
    {
     "hash": "fe5b07f",
     "at": "29 23:05",
     "subject": "Add the store and its commands, with tests for power cuts, failing disks and damage",
     "role": "coder"
    },
    {
     "hash": "18b48c3",
     "at": "29 23:05",
     "subject": "Add tests that run the program",
     "role": "coder"
    },
    {
     "hash": "83df906",
     "at": "29 23:05",
     "subject": "Write down the check times",
     "role": "coder"
    },
    {
     "hash": "8c813f4",
     "at": "29 23:10",
     "subject": "Say exactly what compact keeps of the file",
     "role": "coder"
    }
   ]
  },
  {
   "n": 2,
   "step": 2,
   "title": "Keys that end",
   "what": "A key can get a time in seconds. After that it is gone by itself.",
   "issue": "0002-ends.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F1",
     "title": "An answer of the user was wrong",
     "text": "The agent saw that an answer didn't fit the description of the program, followed the description and said so. The user then corrected the answer.",
     "by": "the questions before the code",
     "where": "plan",
     "commit": "49cfda7"
    }
   ],
   "missed": [],
   "before": "8c813f4",
   "commits": [
    {
     "hash": "0ded1cc",
     "at": "30 00:28",
     "subject": "Add the second request: keys that end by themselves",
     "role": "coder"
    },
    {
     "hash": "78feebf",
     "at": "30 00:30",
     "subject": "Write down the answers and what was chosen for keys that end",
     "role": "coder"
    },
    {
     "hash": "a6503ad",
     "at": "30 00:30",
     "subject": "Let keys end by themselves: put K V ttl SECONDS",
     "role": "coder"
    },
    {
     "hash": "891bb0e",
     "at": "30 00:30",
     "subject": "Write down the check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 3,
   "step": 2,
   "title": "All or nothing",
   "what": "`batch` makes many changes at once, all of them or none.",
   "issue": "0003-batch.md",
   "links": [],
   "note": "It asked ten questions. The review found nothing.",
   "found": [],
   "missed": [],
   "before": "891bb0e",
   "commits": [
    {
     "hash": "e11c7c1",
     "at": "30 00:33",
     "subject": "Add the third request: all or nothing",
     "role": "coder"
    },
    {
     "hash": "49cfda7",
     "at": "30 00:39",
     "subject": "Write down the answers and what was chosen for batch",
     "role": "coder"
    },
    {
     "hash": "5a768fe",
     "at": "30 00:39",
     "subject": "Carry out many changes at once: batch",
     "role": "coder"
    },
    {
     "hash": "7d7f85a",
     "at": "30 00:39",
     "subject": "Write down the check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 4,
   "step": 2,
   "title": "Files that stay small",
   "what": "The program makes its files small by itself.",
   "issue": "0004-tidy.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F2",
     "title": "Rights for single people were dropped",
     "text": "When the program made the file small, it changed without a word who may read the store.",
     "by": "the review",
     "where": "code",
     "commit": "d94a431"
    },
    {
     "id": "F3",
     "title": "One write took 7.6 seconds",
     "text": "With a million keys, the `put` that makes the file small held everybody up.",
     "by": "the review",
     "where": "code",
     "commit": "d94a431"
    }
   ],
   "missed": [
    {
     "id": "W7",
     "title": "A batch that was already visible can go",
     "text": "After a kill at one point while the file is made small, `get` can show a batch that a power cut then takes back. (Simulated.)",
     "points": 3,
     "step": 2
    },
    {
     "id": "W8",
     "title": "Not enough room for a big write",
     "text": "When the store's own data takes a good part of the disk, about a quarter to a half, old data fills the rest. Then no big write and no `compact` works. Small writes still do.",
     "points": 1.5,
     "step": 2
    },
    {
     "id": "W9",
     "title": "A small write fills the disk for a moment",
     "text": "On a rather full disk, each small `put` can take all the room for a moment, and writes of other programs fail.",
     "points": 0.5,
     "step": 2
    }
   ],
   "before": "7d7f85a",
   "commits": [
    {
     "hash": "2a5caec",
     "at": "30 00:43",
     "subject": "Add the fourth request: the files stay small by themselves",
     "role": "coder"
    },
    {
     "hash": "2ce534d",
     "at": "30 00:49",
     "subject": "Write down the answers and what was chosen for tidying",
     "role": "coder"
    },
    {
     "hash": "48905da",
     "at": "30 00:49",
     "subject": "Make the file small by itself when a write finds it too big",
     "role": "coder"
    },
    {
     "hash": "59fd29f",
     "at": "30 00:49",
     "subject": "Write down the check times",
     "role": "coder"
    },
    {
     "hash": "d94a431",
     "at": "30 01:05",
     "subject": "Tidy without a sorted map of all keys, and take the rights for single people along",
     "role": "coder"
    },
    {
     "hash": "3415e73",
     "at": "30 01:05",
     "subject": "Write down how long tidying takes now, and what becomes of the rights",
     "role": "coder"
    },
    {
     "hash": "39d8c9b",
     "at": "30 01:05",
     "subject": "Write down the check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 5,
   "step": 3,
   "title": "Several computers",
   "what": "Three or more computers, called nodes, hold the same data and go on when one of them breaks.",
   "issue": "0005-nodes.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F4",
     "title": "A list of nodes that was changed",
     "text": "The agent asked what a different list of nodes means. The answer was that it is an error. That changed the plan.",
     "by": "the questions before the code",
     "where": "plan",
     "commit": "dc08220"
    },
    {
     "id": "F5",
     "title": "An answer for the time before a restart",
     "text": "A node that had been started again could take an answer that was meant for its earlier run. Then `get` gave an old value. A longer run of the simulation showed it, in run 4,266.",
     "by": "its own long simulation",
     "where": "code",
     "commit": "83836fa"
    }
   ],
   "missed": [
    {
     "id": "W10",
     "title": "A long pause when a node comes back",
     "text": "A node missed 300 MB and comes back. If the leading node dies right then, the group gives no answer for 34 seconds. 10 are allowed.",
     "points": 1.5,
     "step": 3
    },
    {
     "id": "W11",
     "title": "Slow disks stop the group",
     "text": "When every disk is slow, the group stops. Here that begins at about 0.3 to 0.7 seconds for each write to the disk.",
     "points": 1.5,
     "step": 3
    },
    {
     "id": "W12",
     "title": "Big values on a slow network",
     "text": "Values of 1 MB hardly get through a network that carries 1 MB in a second.",
     "points": 1.5,
     "step": 3
    },
    {
     "id": "W13",
     "title": "Many open connections",
     "text": "With 500 to 1000 open connections, new clients or well-behaved ones are cut off.",
     "points": 0.5,
     "step": 3
    },
    {
     "id": "W14",
     "title": "A disk that hangs",
     "text": "While the disk of a node hangs, its clients wait and don't even get a `retry`.",
     "points": 0.5,
     "step": 3
    }
   ],
   "before": "39d8c9b",
   "commits": [
    {
     "hash": "4a3462f",
     "at": "30 04:19",
     "subject": "Add the fifth request: the same store on several computers",
     "role": "coder"
    },
    {
     "hash": "dc08220",
     "at": "30 04:53",
     "subject": "Write down the answers and what was chosen for the nodes",
     "role": "coder"
    },
    {
     "hash": "83836fa",
     "at": "30 04:53",
     "subject": "Run the store on several computers: node",
     "role": "coder"
    },
    {
     "hash": "0d8e432",
     "at": "30 04:53",
     "subject": "Write down the check times",
     "role": "coder"
    },
    {
     "hash": "18c0d7b",
     "at": "30 05:08",
     "subject": "Write down the limits that the review found",
     "role": "coder"
    },
    {
     "hash": "fec9696",
     "at": "30 05:08",
     "subject": "Write down the check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 6,
   "step": 4,
   "title": "Swap",
   "what": "Change a value only if nobody was faster. Among many who try, one wins.",
   "issue": "0006-swap.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F6",
     "title": "Many swaps stopped the whole group",
     "text": "50 clients that send `swap` made the node read each old value from the disk. On a slow disk everybody got only `retry` for 46 seconds. Now it takes 0.1 seconds.",
     "by": "the review",
     "where": "code",
     "commit": "742441d"
    }
   ],
   "missed": [],
   "before": "fec9696",
   "commits": [
    {
     "hash": "71649f0",
     "at": "30 09:09",
     "subject": "Add the sixth request: only if nobody was faster",
     "role": "coder"
    },
    {
     "hash": "6be3253",
     "at": "30 09:13",
     "subject": "Set a value only if it is still the old one: swap",
     "role": "coder"
    },
    {
     "hash": "180ed88",
     "at": "30 09:16",
     "subject": "Write down the answers, what was chosen for swap, and the check times",
     "role": "coder"
    },
    {
     "hash": "742441d",
     "at": "30 09:28",
     "subject": "Let a node compare the value of a swap without its disk",
     "role": "coder"
    },
    {
     "hash": "6b323df",
     "at": "30 09:29",
     "subject": "Write down the check times",
     "role": "coder"
    }
   ]
  },
  {
   "n": 7,
   "step": 4,
   "title": "Keys that end, on nodes too",
   "what": "All nodes agree on when a key has ended, also when their clocks don't.",
   "issue": "0007-ends-on-nodes.md",
   "links": [],
   "note": "It asked four questions. The review found nothing that had to change.",
   "found": [],
   "missed": [
    {
     "id": "W15",
     "title": "A clock that was wrong for a second",
     "text": "One clock is an hour ahead for a second and is put right again. After that, keys can end much too late: a key with 10 seconds lasted 17.5 seconds.",
     "points": 3,
     "step": 4
    }
   ],
   "before": "6b323df",
   "commits": [
    {
     "hash": "a3b2357",
     "at": "30 09:34",
     "subject": "Add the seventh request: keys that end, on nodes too",
     "role": "coder"
    },
    {
     "hash": "3d0ded9",
     "at": "30 09:40",
     "subject": "Let keys end by themselves on nodes too: put K V ttl SECONDS",
     "role": "coder"
    },
    {
     "hash": "236aac8",
     "at": "30 09:44",
     "subject": "Drop ended keys bit by bit, and write down the answers and what was chosen",
     "role": "coder"
    },
    {
     "hash": "3a000a5",
     "at": "30 09:50",
     "subject": "Say exactly when an ended key leaves the memory",
     "role": "coder"
    }
   ]
  },
  {
   "n": 8,
   "step": 5,
   "title": "Repair",
   "what": "Bring back a damaged store up to the first damage, and say what is lost.",
   "issue": "0008-repair.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F7",
     "title": "A mistyped folder, and a disk that fails",
     "text": "Two answers changed the plan. `repair` without a store there is an error, and a disk that can't be read isn't taken for a damaged file.",
     "by": "the questions before the code",
     "where": "plan",
     "commit": "dc60851"
    },
    {
     "id": "F8",
     "title": "Loaded lines before the damage were lost",
     "text": "After one `load` of ten lines with the seventh one damaged, `repair` said `ok 0`. Six writes were still whole.",
     "by": "the review",
     "where": "code",
     "commit": "3eed967"
    },
    {
     "id": "F9",
     "title": "A value could mislead `repair`",
     "text": "If a value holds a copy of another store's file, `repair` could make an empty store out of a good one.",
     "by": "the review",
     "where": "code",
     "commit": "3eed967"
    },
    {
     "id": "F10",
     "title": "The message named the wrong write",
     "text": "It could say that 9 was the last write, though 10 had its `ok`.",
     "by": "the review",
     "where": "code",
     "commit": "3eed967"
    }
   ],
   "missed": [
    {
     "id": "W16",
     "title": "A page in the wrong place",
     "text": "If the disk writes one part of the file's beginning to the place of another, the last confirmed write is gone without a word. The cause is in the file's layout since request 1.",
     "points": 2.5,
     "step": 5
    },
    {
     "id": "W17",
     "title": "Damage in what a crash left",
     "text": "After a crash and damage in the file that it left, `repair` says `ok`, and `compact` can't work.",
     "points": 1.5,
     "step": 5
    },
    {
     "id": "W18",
     "title": "Old stores get less back",
     "text": "One damaged byte among 1,000 loaded lines, in a store that the version before had written: `repair` goes back to before the whole `load`. The way without a method keeps all 778 writes before the damage.",
     "points": 1.5,
     "step": 5
    }
   ],
   "before": "3a000a5",
   "commits": [
    {
     "hash": "51abef4",
     "at": "30 14:00",
     "subject": "Add the eighth request: repair",
     "role": "coder"
    },
    {
     "hash": "dc60851",
     "at": "30 14:09",
     "subject": "Bring back a damaged store up to the first damage: repair",
     "role": "coder"
    },
    {
     "hash": "3eed967",
     "at": "30 14:18",
     "subject": "Keep each good line of a load, never trust a copy in a value, and say when more may be lost",
     "role": "coder"
    }
   ]
  },
  {
   "n": 9,
   "step": 5,
   "title": "Backup",
   "what": "Make a whole copy of a store in a new folder, or none.",
   "issue": "0009-backup.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F11",
     "title": "The rest of a copy was repaired",
     "text": "After a power cut, `repair` worked on the unfinished copy. Now it refuses.",
     "by": "its own long simulation",
     "where": "code",
     "commit": "99e3a25"
    },
    {
     "id": "F12",
     "title": "Two messages that weren't true",
     "text": "One of them calmed somebody who had just lost a store.",
     "by": "the review",
     "where": "code",
     "commit": "6bb8017"
    }
   ],
   "missed": [
    {
     "id": "W19",
     "title": "A backup into the store's own folder",
     "text": "It works, and under a name that the program uses itself, the store can't be used until that folder is moved away. Whoever wrote the request wanted a refusal, but nobody had asked.",
     "points": 1.5,
     "step": 5
    },
    {
     "id": "W20",
     "title": "A killed backup blocks the next one",
     "text": "After a kill at one certain point a whole copy lies there under another name, and the same `backup` refuses. It says why.",
     "points": 0.5,
     "step": 5
    }
   ],
   "before": "3eed967",
   "commits": [
    {
     "hash": "6f9f9ba",
     "at": "30 14:24",
     "subject": "Add the ninth request: backup",
     "role": "coder"
    },
    {
     "hash": "99e3a25",
     "at": "30 14:29",
     "subject": "Make a copy of a store in a new folder: backup",
     "role": "coder"
    },
    {
     "hash": "6bb8017",
     "at": "30 14:34",
     "subject": "Say more exactly what is in the way of a backup, and what isn't an unfinished copy",
     "role": "coder"
    }
   ]
  },
  {
   "n": 10,
   "step": 5,
   "title": "Count",
   "what": "Say how many keys there are, all of them or those that start alike.",
   "issue": "0010-count.md",
   "links": [],
   "note": null,
   "found": [
    {
     "id": "F13",
     "title": "There was no test at all",
     "text": "The step that writes the tests had failed, the agent didn't notice, and it handed `count` over as tested. The program was right.",
     "by": "the review",
     "where": "test",
     "commit": "4bf5e42"
    }
   ],
   "missed": [],
   "before": "6bb8017",
   "commits": [
    {
     "hash": "6ccdbb1",
     "at": "30 14:34",
     "subject": "Add the tenth request: count",
     "role": "coder"
    },
    {
     "hash": "9fa7b15",
     "at": "30 14:36",
     "subject": "Say how many keys there are: count",
     "role": "coder"
    },
    {
     "hash": "4bf5e42",
     "at": "30 14:39",
     "subject": "Add the tests for count that were missing",
     "role": "coder"
    }
   ]
  },
  {
   "n": 11,
   "step": 5,
   "title": "A long list in parts",
   "what": "Read a long list piece by piece.",
   "issue": "0011-page.md",
   "links": [],
   "note": "The review found nothing.",
   "found": [],
   "missed": [],
   "before": "4bf5e42",
   "commits": [
    {
     "hash": "9722e4d",
     "at": "30 14:39",
     "subject": "Add the eleventh request: a long list in parts",
     "role": "coder"
    },
    {
     "hash": "54d497a",
     "at": "30 14:41",
     "subject": "Show a long list in parts: scan after KEY limit N",
     "role": "coder"
    }
   ]
  }
 ],
 "four": {
  "ways": [
   "Plain",
   "Light",
   "Light with lasting tests",
   "Full method"
  ],
  "steps": [
   {
    "title": "The store",
    "what": "put, get, delete, scan, load and compact on one computer",
    "dollars": [
     3.34,
     7.1,
     11.3,
     17.25
    ],
    "ai_minutes": [
     6.5,
     12.9,
     20.0,
     37.8
    ],
    "check_minutes": [
     0.9,
     4.6,
     24.0,
     52.7
    ],
    "whole_minutes": [
     7.4,
     16.8,
     43.5,
     58.3
    ],
    "causes": [
     5,
     6,
     3,
     6
    ],
    "weighted": [
     10,
     10.5,
     7,
     11
    ],
    "clean": [
     3.88,
     3.83,
     4.12,
     3.38
    ],
    "product": [
     719,
     1034,
     1165,
     931
    ],
    "tests": [
     625,
     386,
     1771,
     1603
    ],
    "complexity": [
     24,
     28,
     25,
     10
    ]
   },
   {
    "title": "Three changes",
    "what": "keys that end by themselves, many writes at once or none, and files that stay small",
    "dollars": [
     5.55,
     11.83,
     14.05,
     31.41
    ],
    "ai_minutes": [
     9.8,
     20.4,
     22.5,
     52.5
    ],
    "check_minutes": [
     5.7,
     19.7,
     45.6,
     85.0
    ],
    "whole_minutes": [
     14.9,
     40.2,
     67.7,
     110.0
    ],
    "causes": [
     6,
     3,
     5,
     5
    ],
    "weighted": [
     5,
     5,
     4.5,
     5
    ],
    "clean": [
     3.96,
     3.33,
     4.0,
     3.38
    ],
    "product": [
     974,
     1542,
     1441,
     1172
    ],
    "tests": [
     1121,
     699,
     2625,
     4693
    ],
    "complexity": [
     30,
     29,
     28,
     10
    ]
   },
   {
    "title": "Several computers",
    "what": "three or more nodes with the same data, which go on when one breaks",
    "dollars": [
     8.53,
     14.48,
     43.68,
     47.0
    ],
    "ai_minutes": [
     20.3,
     31.0,
     73.8,
     87.3
    ],
    "check_minutes": [
     14.8,
     28.5,
     194.5,
     198.2
    ],
    "whole_minutes": [
     35,
     58,
     258,
     233
    ],
    "causes": [
     6,
     5,
     3,
     7
    ],
    "weighted": [
     8.5,
     5.5,
     4.5,
     10
    ],
    "clean": [
     4.08,
     3.88,
     3.54,
     3.71
    ],
    "product": [
     3013,
     4568,
     4842,
     2999
    ],
    "tests": [
     2588,
     1250,
     5765,
     11060
    ],
    "complexity": [
     41,
     56,
     73,
     10
    ]
   },
   {
    "title": "Two changes",
    "what": "change a value only if nobody was faster, and keys that end on all nodes",
    "dollars": [
     7.96,
     13.99,
     17.81,
     41.18
    ],
    "ai_minutes": [
     14.4,
     21.3,
     25.5,
     58.2
    ],
    "check_minutes": [
     17.0,
     23.5,
     63.9,
     267
    ],
    "whole_minutes": [
     31,
     44,
     91,
     268
    ],
    "causes": [
     3,
     1,
     1,
     2
    ],
    "weighted": [
     5,
     3,
     1.5,
     2
    ],
    "clean": [
     4.21,
     3.42,
     3.46,
     3.75
    ],
    "product": [
     3463,
     5180,
     5218,
     3222
    ],
    "tests": [
     3267,
     1554,
     6785,
     14467
    ],
    "complexity": [
     47,
     65,
     73,
     10
    ]
   },
   {
    "title": "Four changes",
    "what": "repair a damaged store, make a copy, count, and read a long list in parts",
    "dollars": [
     6.07,
     15.45,
     16.47,
     46.54
    ],
    "ai_minutes": [
     10.6,
     25.8,
     24.3,
     74.5
    ],
    "check_minutes": [
     7.0,
     20.9,
     47.7,
     333.7
    ],
    "whole_minutes": [
     17.8,
     46.6,
     72.6,
     363.4
    ],
    "causes": [
     8,
     5,
     2,
     5
    ],
    "weighted": [
     15.5,
     7.5,
     2,
     7.5
    ],
    "clean": [
     4.125,
     3.625,
     3.625,
     3.417
    ],
    "product": [
     3875,
     6207,
     5861,
     3849
    ],
    "tests": [
     4049,
     1925,
     8310,
     20698
    ],
    "complexity": [
     59,
     65,
     73,
     10
    ]
   }
  ]
 },
 "others": [
  {
   "repo": "https://github.com/radumarias/minikv-plain",
   "page": "https://claude.ai/artifact/Hb2oZk1xbA2sgMMWGqRCwu"
  },
  {
   "repo": "https://github.com/radumarias/minikv-light",
   "page": "https://claude.ai/artifact/HaLpDxbo2Qz31rdLZ8ecGC"
  },
  {
   "repo": "https://github.com/radumarias/minikv-light-lasting-tests",
   "page": "https://claude.ai/artifact/QqQRTjbVGVTABUb6Y1iT5Q"
  },
  {
   "repo": "https://github.com/radumarias/minikv-full",
   "page": "https://claude.ai/artifact/9bV9phY1TaCnZrGiyK7ts3"
  }
 ],
 "diagram": {
  "nodes": {
   "ask": [
    "person",
    "The user",
    "writes a request"
   ],
   "questions": [
    "coder",
    "Coding agent",
    "asks what is open"
   ],
   "answers": [
    "person",
    "The user",
    "answers"
   ],
   "build": [
    "coder",
    "Coding agent",
    "builds and tests it"
   ],
   "checks": [
    "auto",
    "Automatic",
    "the checks run"
   ],
   "review": [
    "other",
    "Reviewing agent",
    "reads and tries it"
   ],
   "done": [
    "auto",
    "Finished",
    "the next request"
   ]
  },
  "edges": "ask --> questions\nquestions --> answers\nanswers --> build\nbuild --> checks\nchecks -.->|red| build\nchecks -->|green| review\nreview -.->|a mistake| build\nreview -->|nothing left| done",
  "steps": [
   {
    "at": "ask",
    "text": "The user wants to get a damaged store back, up to the first damage. An AI played the user."
   },
   {
    "at": "questions",
    "via": [
     "ask>questions"
    ],
    "text": "Before any code the agent asks nine questions, all in one list. What if the folder isn't there? What if the disk itself can't be read?"
   },
   {
    "at": "answers",
    "via": [
     "questions>answers"
    ],
    "text": "Two of the answers change the plan. Both cases shall be errors, and nothing may be touched."
   },
   {
    "at": "build",
    "via": [
     "answers>build"
    ],
    "text": "The agent builds `repair` and writes its tests."
   },
   {
    "at": "checks",
    "via": [
     "build>checks"
    ],
    "green": [
     "checks"
    ],
    "text": "All checks are green."
   },
   {
    "at": "review",
    "via": [
     "checks>review"
    ],
    "red": [
     "review"
    ],
    "text": "A second agent, which didn't write the code, has the user's words beside it and tries the example from the request. The answer is `ok 0`, though six writes are still whole. It finds two more mistakes."
   },
   {
    "at": "build",
    "via": [
     "review>build"
    ],
    "text": "The first agent corrects all three."
   },
   {
    "at": "review",
    "via": [
     "checks>review"
    ],
    "green": [
     "review"
    ],
    "text": "The second look finds nothing."
   },
   {
    "at": "done",
    "via": [
     "review>done"
    ],
    "text": "The change is finished, 26 minutes after the request."
   }
  ]
 }
};
