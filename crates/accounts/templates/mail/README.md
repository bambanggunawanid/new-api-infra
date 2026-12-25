# Texts of the e-mails

One file for each kind in `blance_shapes::NoticeKind`: `<kind>.en.txt` and `<kind>.id.txt` for customers, `<kind>.ops.txt` for
operators. The first line is the subject. After the blank line comes the text. The names are the fields of the kind, and:

| Name | Prints |
|---|---|
| `brand`, `site`, `support` | as in `crates/site/content/names.toml` |
| `ops` | `OPS_URL`, only in `.ops.txt` |
| `level` | micro-rupiah: below which balance this customer is told, only in `low_balance` |

| Filter | Takes | Prints |
|---|---|---|
| `rupiah` | micro-rupiah. A field in whole rupiah (`amount_idr`, `paid_in_idr`) is multiplied by 1.000.000 in the text. | `Rp 162.500` |
| `date` | `Ms` | the day in the language of the mail: `23 Dec 2026`, `23 Des 2026` |
| `time` | `Ms` | the time with the name of the zone: `14:32 WIB` |

- Date and time are in the zone of the account, in `.ops.txt` in WIB.
- `reason`, `answer`, `text` and `summary` are shown as the operator typed them. The form must say in which language the
  customer reads.
- The operators' bot shows the same `.ops.txt` files in Telegram. The customers' bot uses none of these files: some of them link
  to the page Money, and nothing it says may lead to a payment.
- A line that ends with `: ` and an address of ours becomes a link in the HTML: the words before the colon, from the last
  comma or full stop on. The first of them becomes the button, so it is the most important one, on a line of its own, and
  says what to do: `To go on now, raise the cap: {{ site }}/app/keys/…`.
