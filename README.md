# minikv, built in the light way

The AI asked its questions first. Then it built each change with its own tests, and a second AI reviewed the result with the user's words beside it.

minikv is a small program that stores values under names, on one computer or on several. It was built from nothing **four times, each time in another way of working**, and changed in the same way ten more times. It cost twice as much as working without a method and left more than a quarter fewer weak spots. The one review found most of the mistakes that would have hurt.

* **[The timeline](TIMELINE.md):** each request with its commits, what was found while it was built, and what got through.
* **[The page](https://claude.ai/artifact/HaLpDxbo2Qz31rdLZ8ecGC)** shows the same with a moving diagram. Its source is in `docs/`.

> **This is an example, not a program to use.** It has 20 known weak spots, some of which can lose data, and they were left in on purpose. An AI also played the person who asked, answered and approved. Nobody real reviewed this code.

## The four ways

| | AI, at list price | Time | Weak spots left | Clean code, 1 to 5 | Code and timeline | Page |
|---|---:|---:|---:|---:|---|---|
| Plain | $31.45 | 1 h 46 min | 44 points | 4.05 | [minikv-plain](https://github.com/radumarias/minikv-plain), [timeline](https://github.com/radumarias/minikv-plain/blob/main/TIMELINE.md) | [page](https://claude.ai/artifact/Hb2oZk1xbA2sgMMWGqRCwu) |
| **Light, this one** | $62.85 | 3 h 26 min | 31.5 points | 3.62 | [minikv-light](https://github.com/radumarias/minikv-light), [timeline](https://github.com/radumarias/minikv-light/blob/main/TIMELINE.md) | [page](https://claude.ai/artifact/HaLpDxbo2Qz31rdLZ8ecGC) |
| Light with lasting tests | $103.31 | 8 h 53 min | 19.5 points | 3.75 | [minikv-light-lasting-tests](https://github.com/radumarias/minikv-light-lasting-tests), [timeline](https://github.com/radumarias/minikv-light-lasting-tests/blob/main/TIMELINE.md) | [page](https://claude.ai/artifact/QqQRTjbVGVTABUb6Y1iT5Q) |
| Full method | $183.38 | 17 h 13 min | 35.5 points | 3.53 | [minikv-full](https://github.com/radumarias/minikv-full), [timeline](https://github.com/radumarias/minikv-full/blob/main/TIMELINE.md) | [page](https://claude.ai/artifact/9bV9phY1TaCnZrGiyK7ts3) |

A lower number of points is better. Each way was built once, so small differences say nothing. [The whole comparison](https://claude.ai/artifact/UhTD2yvjgFX9G8NkAQW9pH) has the details. The full method was developed in [machined](https://github.com/radumarias/machined). The pages and the comparison open for others only once their owner has shared them. Everybody who can read the repos can read the timelines.

## Try it

You need Linux and Rust.

```
cargo build --release
target/release/minikv shop put milk 2     # ok 1
target/release/minikv shop get milk       # 2
```

[INTERFACE.md](INTERFACE.md) has all commands. `scripts/check.sh` runs the checks.

## What is where

* `src/` is the program, and `tests/` are its tests.
* `issues/` holds each request with the questions, the answers and what was chosen.
* `AGENTS.md` is the way of working in one page.

License: [Apache 2.0](LICENSE)
