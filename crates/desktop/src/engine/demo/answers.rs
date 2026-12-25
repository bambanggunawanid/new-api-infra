//! What the demo writes. Long enough to show tables, code and lists, and to be read as an answer.

pub(super) const RETRY_QUESTION: &str =
    "Our payment webhook sometimes fails. What retry schedule should we use, and can you show it in Rust?";

pub(super) const RETRY: &str = r#"Use **exponential backoff with full jitter**, and make the handler *idempotent*, so that a repeated delivery cannot credit twice.

### Schedule

| Attempt | Base delay | Longest wait | Give up |
|:--|--:|--:|:--|
| 1 | 1 s | 1 s | no |
| 2 | 4 s | 5 s | no |
| 3 | 16 s | 21 s | no |
| 4 | 64 s | 85 s | yes, alert |

### Code

```rust
/// Full jitter: a random wait between zero and the capped step.
fn delay(attempt: u32, rng: &mut impl Rng) -> Duration {
    let step = 1_000u64 << (2 * attempt.min(5));
    Duration::from_millis(rng.random_range(0..=step))
}
```

Two rules matter more than the numbers:

1. Store the `event_id` in a table with a **unique** index before you act on it.
2. Answer `200` only after the row is committed.
"#;

pub(super) const DEAD_QUESTION: &str = "And what happens to an event after the fourth attempt?";

pub(super) const DEAD: &str = r#"Move it to a table of its own and tell a person. Do not drop it, and do not retry forever.

- Keep the raw body, the headers and the last error.
- Send **one** alert for a group of failures, not one for each event.
- Give the person a button that sends the event through the same handler again. Because the handler is idempotent, pressing it twice is harmless.

> A queue that nobody looks at is a slower way of losing data. Put the number of waiting events on the page your team opens every morning.

Most providers also offer a list of past events. Compare it with your table once a day, and you will find the deliveries that never reached you at all.
"#;

const LONG: &str = r#"Here is a longer explanation, one step at a time.

## What an index does

A table without an index is a book without a list of contents: to find one line, the database reads every page. An index is a second, much smaller book that is **sorted** by the columns you search for, and every entry says on which page the full row stands.

```sql
CREATE INDEX orders_by_customer
    ON orders (customer_id, created_at DESC);
```

With this index the question below needs three small reads, however many orders there are.

```sql
SELECT id, total
FROM orders
WHERE customer_id = 42
ORDER BY created_at DESC
LIMIT 20;
```

## What it costs

Every index has to be kept up to date. Each `INSERT` writes the row *and* one entry in every index, so ten indexes make a write roughly ten times as much work.

| Index | Size | Reads that use it | Worth it |
|:--|--:|--:|:--|
| customer, date | 84 MB | 41.200 a day | yes |
| status | 61 MB | 12 a day | no |
| total | 58 MB | 0 a day | no |

## How to decide

1. Look at the slowest questions first, not at the tables.
2. Put the column that is compared with `=` in front, and the one that is sorted behind it.
3. Measure again after a week, and remove what nobody uses.

An index that no query uses is not harmless. It costs space, memory and time at every write.
"#;

const SHORT: &str = "Yes. Set the limit on the key and not in your own code: then it also holds when your code has a mistake. \
A key that reaches its cap is refused *before* the model is asked, so the refused requests cost nothing.\n\n\
If you share one key between several services, you cannot see which of them spends. Give each service a key of its own, \
with a cap that fits its normal day, and look at the page once a week.\n";

/// The answer to any question, always the same one for the same question.
pub(super) fn answer(question: &str) -> &'static str {
    let small = question.to_lowercase();
    if small.contains("webhook") || small.contains("retry") {
        RETRY
    } else if small.contains("index") || small.contains("sql") || small.contains("demo long") {
        LONG
    } else if small.contains("fourth") || small.contains("event") {
        DEAD
    } else {
        SHORT
    }
}
