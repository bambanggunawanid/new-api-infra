# How fast it is, how much memory it takes, and how that was measured

Measured on 24 December 2026. Repeat it with these commands; each writes its result into `target/bench`:

```bash
# old gateway and new server under the same load, 10 minutes: compare.md. The old program comes out of its image, which needs Docker.
OLD_IMAGE=calciumion/new-api:v1.0.0-rc.52 BENCH_TLS=1 crates/bench/compare.sh
BENCH_DOORS=direct,new BENCH_TLS=1 crates/bench/compare.sh     # the new server alone
crates/bench/soak.sh 1000000 60                                # a million requests in an hour, looks for leaks: soak.md
```

A small leak test with 4.000 requests runs with every `cargo xtask e2e`.

## In short

Both gateways reach the model over TLS and HTTP/2, as they reach the real ones.

| | Old gateway | New server |
|---|---|---|
| Time added to the first word, 200 streams at once: half of the requests / 99 of 100 | 2.2 / 11.9 ms | 1.3 / 2.4 ms |
| The same with 500 streams | 3.0 / 146 ms | 1.2 / 2.2 ms |
| Time added to each later piece of an answer, 200 streams: half / 99 of 100 | 0.19 / 0.62 ms | 0.15 / 0.36 ms |
| Most requests a second with two cores | 330 | 3,600 to 4,700 |
| Processor time for one answer, 200 streams at once | 7.5 ms | 3.6 ms |
| Memory at rest after the start / with 500 streams | 73 / 213 MB | 35 / 63 MB |
| From start to the first good answer | 174 ms | 37 ms |

**The goal is reached.** It says: at most twice what the first prototype added (first word 1.6 / 5.8 / 8.8 ms, later pieces 0.22 / 0.88 /
3.2 ms for half / 95 / 99 of 100), at least half of its requests a second, and in none of these more than 10 % worse than the old
gateway. `compare.sh` checks this and fails when it is missed.

**In two places it is slower**, both only when 64 customers ask again without a pause; the goal does not look at that. Half of the first words then
come after 8 ms instead of the 5 ms of the old gateway, while ten times as many are answered. And on a disk that needs
4 ms more for a commit the server answers about a seventh less than before its last repair (the last table of "What was found and
repaired").

A customer who talks to one model does not feel any of this: a model needs 300 ms and more for its first word, and both add
one to three. The differences count when many come at once, and in how small the machine can be.

## What was compared

- **Machine:** a virtual machine with 4 cores (Intel Xeon, 2.1 GHz) and 15 GB. Not the ARM machine that will serve customers.
- **Cores:** the gateway had two for itself (2 and 3); customers and the stand-in for the model had the other two.
- **Others on the machine:** other programs used it all the time (load average 16 to 35). Therefore gateways, customers and
  stand-in all ran with real-time priority: nothing else could take a processor from them. Without it the slowest one in a hundred
  was many times slower, by chance. Shared caches, the shared disk and the host below still disturb a little: the same
  program differed by up to 30 % between two series, so compare only numbers of one series.
- **Order:** direct, old, new; then direct, new, old; then as at first. The tables show the median of three runs of five seconds.
- **The load:** 100 customers with one key each, `POST /v1/messages` as a stream, 250 tokens of question. The model begins after
  200 ms and sends an event every 40 ms, 25 (32 streams) or 50 of them (200 and 500 streams); with one stream it begins after
  20 ms and sends 10. For the highest rate it sends 50 events at once and everybody asks again immediately.
- **The same work:** both check the key and its cap, hold credit, forward, count, charge, and write to a database on the disk.
  After each run the number of charged rows was equal to the number of answers: 19,066 of the old one, 107,198 of the new one.
  Both make the disk confirm what they write: the old one six to eight times for an answer, the new one 0.7 to 2 times, less when many ask at once
  (counted from outside, with strace). While requests run, the old gateway's credit is lower by what it holds, and exact again after.
  One difference remains: the old gateway holds only the price of the question, the new one also that of the longest answer that
  was allowed.
- **The old gateway:** the program from its image (new-api 1.0.0-rc.52), started without Docker as the new one was, with its own
  new database and the settings of the shop. The payment service that stands in front of it is not in the way of a model request:
  the proxy sends `/v1/` straight to the gateway, and the service only guards the making of keys. Two settings differ from the
  shop: its refusal "processor of the machine above 90 %" was off, because others kept the machine busy; and credit stayed below
  10 dollars, because above that it does not hold anything. nginx and the tunnel stand in front of both and were left out.
- **How time is taken:** customers and model are one program with one clock, and the model writes the time into every event. "Added"
  is what is left when the model's own time is taken off. The lines "direct" show what the measurement itself adds; they go to the
  model over plain HTTP, so the cost of TLS counts as added by the gateways.

## The numbers

Added time in milliseconds: half of all / 95 of 100 / 99 of 100. Model over TLS and HTTP/2 (`BENCH_TLS=1 crates/bench/compare.sh`):

| Streams | | First word | Each later event | Processor time for one answer | Cores used | Most memory |
|---|---|---|---|---|---|---|
| 1 | direct | 0.27 / 0.33 / 0.39 | 0.04 / 0.06 / 0.08 | | | |
| 1 | old | 2.75 / 3.45 / 4.76 | 0.22 / 0.30 / 0.42 | 8.3 ms | 0.11 | 99 MB |
| 1 | new | 1.53 / 2.02 / 3.00 | 0.17 / 0.24 / 0.31 | 3.3 ms | 0.04 | 47 MB |
| 32 | direct | 0.26 / 0.30 / 0.34 | 0.04 / 0.07 / 0.09 | | | |
| 32 | old | 2.55 / 3.22 / 3.86 | 0.20 / 0.31 / 0.45 | 9.5 ms | 0.25 | 102 MB |
| 32 | new | 1.50 / 1.86 / 2.30 | 0.16 / 0.24 / 0.34 | 4.1 ms | 0.11 | 47 MB |
| 200 | direct | 0.21 / 0.27 / 0.31 | 0.06 / 0.11 / 0.14 | | | |
| 200 | old | 2.15 / 3.70 / 11.9 | 0.19 / 0.34 / 0.62 | 7.5 ms | 0.68 | 144 MB |
| 200 | new | 1.28 / 1.74 / 2.36 | 0.15 / 0.27 / 0.36 | 3.6 ms | 0.33 | 51 MB |
| 500 | direct | 0.25 / 0.35 / 0.42 | 0.09 / 0.17 / 0.23 | | | |
| 500 | old | 2.96 / 40.7 / 146 | 0.26 / 2.85 / 14.0 | 5.9 ms | 1.33 | 213 MB |
| 500 | new | 1.17 / 1.54 / 2.20 | 0.16 / 0.29 / 0.39 | 2.6 ms | 0.60 | 63 MB |

The same over plain HTTP/1.1, first word only: with 200 streams old 1.87 / 2.53 / 6.13 and new 1.09 / 1.56 / 2.62, with 500 streams old
2.48 / 36.0 / 107 and new 1.09 / 1.55 / 2.35.

| Customers who ask again at once | | Requests a second, TLS / plain | Processor time for one answer | Cores used | First word |
|---|---|---|---|---|---|
| 1 | old | 211 / 225 | 5.4 ms | 1.15 | 2.0 / 2.9 / 4.9 |
| 1 | new | 608 / 649 | 1.5 ms | 0.94 | 0.95 / 1.6 / 2.0 |
| 64 | old | 328 / 325 | 5.0 ms | 1.64 | 5.4 / 434 / 1,040 |
| 64 | new | 4,677 / 3,602 | 0.36 ms | 1.67 | 7.7 / 11.3 / 14.1 |

After the load the old gateway kept 133 MB, the new one 70 MB.

- With 64 customers who never pause, half of the first words come later from the new server (8 ms) than from the old one (5 ms),
  because it answers more than ten times as many of them in the same time. The slow ones are the other way round: 14 ms against a second.
- One answer costs less when many run, because one waking of the program then serves several of them.
- Percentiles with one stream rest on about 60 answers in each run: its last number is rough.

### On a quiet machine

The numbers above come from a machine that others kept busy. Repeated later that day with nothing else running (load average 1),
three runs of five seconds, model over TLS and HTTP/2:

| Streams | Old, first word | New, first word | Processor time, old / new | Most memory, old / new |
|---|---|---|---|---|
| 1 | 2.75 / 4.83 / 5.22 | 1.96 / 3.23 / 4.73 | 7.2 / 3.2 ms | 100 / 49 MB |
| 32 | 2.51 / 3.40 / 4.79 | 1.54 / 2.16 / 2.60 | 8.5 / 3.3 ms | 103 / 49 MB |
| 200 | 2.10 / 3.39 / 6.98 | 1.38 / 2.15 / 3.77 | 7.0 / 3.3 ms | 145 / 53 MB |
| 500 | 3.54 / 57.1 / 182 | 1.39 / 2.18 / 3.98 | 6.1 / 2.5 ms | 214 / 65 MB |

64 customers who never pause: 339 requests a second with the old gateway, 4,535 with the new server.

Here a single request takes longer than on the busy machine, with both gateways, and the new server missed the goal for one stream
(1.96 instead of 1.60 ms). The cause is the processor, not the program: with nothing to do it falls asleep, and each waking costs time.
With loops that keep it awake and take only what nobody wants, the same program added 1.17 ms with one stream and 0.86 ms with 200,
the old gateway 2.09 and 1.73 ms. The goal was set with processors that were awake, so `compare.sh` keeps them awake by itself;
`BENCH_AWAKE=0` shows what a quiet server does.

## Leak test

Two servers on one database, 1,050,000 requests in 63 minutes, spread evenly (`crates/bench/soak.sh 1000000 60`). Beside them 40 streams
of ten seconds ran all the time, and 24 dashboards and programs listened to live events. The requests were messages, chat and responses, as a
stream and in one piece, some converted from one format into the other, counted tokens, lists of models, and wrong requests. Half of
them reached the model over plain HTTP, the other half over TLS and HTTP/2. Of every nine customers one left before the answer began, one after
its head and one in the middle. In one of twenty requests each the model maker was down, broke off, or sent an error in the middle.
Every one of the requests ended in the way that was expected for its kind; the test fails when a single one does not.

Each number is for the first + the second server, taken when nothing ran (load average of the machine 9 to 44):

| Requests | Minutes | Live memory, MB | Occupied memory, MB | Tasks | Open files and connections | of them to the model maker | Open holds |
|---|---|---|---|---|---|---|---|
| 0 | 0 | 32.9 + 33.0 | 61 + 61 | 55 + 56 | 53 + 53 | 12 + 12 | 0 |
| 50,000 (warm) | 3 | 22.4 + 22.7 | 71 + 74 | 78 + 76 | 83 + 83 | 30 + 30 | 0 |
| 150,000 | 9 | 24.7 + 24.4 | 78 + 74 | 82 + 83 | 87 + 90 | 34 + 37 | 0 |
| 250,000 | 15 | 25.6 + 22.0 | 81 + 73 | 73 + 71 | 78 + 78 | 25 + 25 | 0 |
| 350,000 | 21 | 24.8 + 24.4 | 61 + 57 | 73 + 72 | 78 + 79 | 26 + 26 | 0 |
| 450,000 | 27 | 27.9 + 25.4 | 60 + 59 | 94 + 90 | 99 + 97 | 46 + 44 | 0 |
| 550,000 | 33 | 27.0 + 24.3 | 65 + 59 | 85 + 80 | 90 + 87 | 40 + 36 | 0 |
| 650,000 | 39 | 28.3 + 25.1 | 72 + 58 | 99 + 101 | 104 + 108 | 51 + 55 | 0 |
| 750,000 | 45 | 28.5 + 25.3 | 64 + 58 | 89 + 91 | 94 + 98 | 42 + 45 | 0 |
| 850,000 | 51 | 27.9 + 24.6 | 68 + 63 | 85 + 84 | 90 + 91 | 37 + 38 | 0 |
| 950,000 | 57 | 27.8 + 27.1 | 68 + 59 | 95 + 97 | 100 + 104 | 47 + 51 | 0 |
| 1,050,000 | 63 | 27.8 + 23.9 | 67 + 59 | 86 + 82 | 90 + 89 | 37 + 36 | 0 |
| 100 seconds later | 65 | 28.2 + 22.9 | 58 + 49 | 54 + 54 | 64 + 64 | 12 + 12 | 0 |

Under load a server had up to 407 tasks and 240 open files. The twelve connections that stay are the warm ones over HTTP/2: two for each
provider that is reached that way, as before the first request. The files that remain are the connections to the database, which are
opened when they are first needed. The live memory grows by about 5 MB in the first half hour, while the database fills its caches, and then
stays. The books were right at the end.

The same number of requests as fast as the servers could answer (28 minutes, about 600 a second) came back in the same way: live memory
25.3 + 23.5 MB when warm and 31.2 + 26.4 MB at the end, tasks, connections and holds as before the first request.

**What the tests can see.** By its limits the long one finds 30 bytes a request that stay. The short one, 4,000 requests with every `cargo xtask e2e`,
finds 5 KB a request, and one lost task or open file in some 500 requests. This was tried with the short one: 8 KB a request, a file and a task in every
200th request, and a request that never ends in the numbers were built in one after the other, and each made the short test fail.

## What was found and repaired

- **Memory of the server that does the regular work grew from 68 to 213 MB in 315,000 requests**, while its live memory stayed flat.
  SQLite took its memory from the allocator of the system, which kept what was given back in a pool for each thread. Now SQLite
  uses the same allocator as the rest, and its memory is part of the number that tells a leak.
- **While a model maker had trouble, every customer waited up to 0.4 seconds, once a minute.** The job that tells the operators looked
  for the most frequent error inside a write transaction. It now looks before it.
- **Commits to the disk.** The profiler showed three large costs: threads that go to sleep and are woken again (about a third with
  200 streams), the database writer (a fifth) and the network (a sixth). The first and the last belong to the system. The writer made three
  commits for a lone request; one of them only lowers a hold and nobody waits for it, so it now travels with the next commit.

| | Before | After |
|---|---|---|
| Commits for one answer, all loads together | 1.41 | 1.17 |
| Disk of this machine: first word with 200 streams, median | 1.18 ms | 1.23 ms (no difference) |
| Disk that needs 4 ms more for a commit, as a network volume may: first word with 200 streams, median | 9.9 and 10.1 ms | 7.3 and 7.4 ms |
| The same disk, one customer who asks again at once | 59 and 56 a second | 64 and 65 a second |
| The same disk, 64 customers who never pause | 521 and 563 a second | 475 and 463 a second |

The last line is a loss, probably because commits now begin sooner and carry fewer requests each. It shows only when everybody asks
without a pause on such a slow disk; real answers take seconds, and there the first word counts.

## What these numbers do not say

- The ARM machine that will serve customers has other processors and a network disk. Run `compare.sh` there once, with
  `BENCH_DOORS=direct,new`.
- Real model makers are reached through the internet; here the model was on the same machine. Lost packets and long ways are not in
  these numbers.
- nginx, the tunnel and Cloudflare add their own time, the same for both.
- An hour of leak test is not a month. `/metrics` shows live memory, tasks and open holds of the running server.
