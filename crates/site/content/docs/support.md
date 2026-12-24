+++
title = "Support"
summary = "Where to write when something does not work, what to send, and what to check first."
group = "Help"
order = 20
updated = 2026-12-23
+++

## Contact

Write to [{{ support }}](mailto:{{ support }}).

If your question is about a key, a request or a payment, look at the website first. The page [Keys](/app/keys) shows why a key stopped, [Requests](/app/requests) shows what each request cost or why it was refused, and [Money](/app/money) shows the state of each payment.

## What to send

For a question about a request:

- The request ID. It is in the header `x-request-id` of every answer, and on the page of the request.
- When it happened, with your time zone.
- The name of the key.
- The model ID and the endpoint.
- The HTTP status and the error code.

For a request that was refused, the time, the name of the key and the code matter most. When many requests are refused for the same reason, only the ID of the newest one in each hour is kept.

For a question about a payment, send the order number. It looks like `TU-20261223-7KQ2MZ` and stands on the page of the payment.

> **Note.** Never send an API key, a token, a password or a code. We never ask for them. If you sent a key by mistake, delete it under [Keys](/app/keys) and create a new one.

## Check first

- **A request returns an error.** Look up its code on the page [Errors](/docs/errors). It says what to do. With 403 [`key_blocked`](/docs/errors#key_blocked) or [`account_on_hold`](/docs/errors#account_on_hold), write to us.
- **A request returns 500 or 503.** Try again after a few seconds. If it stays, send us the request ID.
- **An answer ends too early.** The page of the request says whether the limit was lowered. See [Lowered answer limit](/docs/limits#lowered-answer-limit).

## Payments

- **You paid, and the credit is not there.** Open the payment under [Money](/app/money) and select **Check again**. If the credit is still missing, write to us with the order number.
- **The page says "Being checked".** Something about the payment did not match, for example the amount. We look at it by hand.
- **You paid after the time had run out.** The credit is still added when the right amount reaches us.
- **The page says "Closed".** We closed the payment without adding credit. If you think that this is wrong, write to us.

## If a key leaks

1. Pause or delete the key under [Keys](/app/keys). The next request with it is refused. To end requests that are running, choose to stop them too when you pause.
2. Create a new key and put it into your app.
3. Look at the requests of the old key.

> **Money.** Requests made with a leaked key are charged, up to the cap of the key. A cap for a day, a week or a month counts for each period.
