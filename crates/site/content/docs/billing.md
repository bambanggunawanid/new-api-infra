+++
title = "Billing and credit"
summary = "How credit, holds and costs work, with an example in rupiah. How to add credit, and what a broken or stopped request costs."
group = "Guides"
order = 14
updated = 2026-12-23
+++

You add credit first and pay each request from it. Everything is in rupiah. There is no invoice at the end of the month and no exchange rate.

## What a request costs

Every model has a price for one million input tokens and one for one million output tokens. The [price list](/docs/models#prices) shows today's prices.

```text Cost of a request
input tokens  × input price  ÷ 1.000.000
+ output tokens × output price ÷ 1.000.000
```

- Cached input and cache writes have their own prices and their own lines.
- Thinking and reasoning count as output, also when you do not see them.
- When you send tools, the maker adds some tokens of its own to the input. They count.
- The price at the start of the request applies.

We calculate in millionths of a rupiah and do not round the cost of a request. Lists show whole rupiah, so a very small cost appears as `< Rp 1`. The page of a request shows the exact lines.

## What is held

We cannot know before a request how long the answer will be. So three things happen:

1. **Hold.** We work out the most the request can cost: a high estimate of the input, plus the whole answer limit. This amount is held. It is not spent, but no other request can use it.
2. **Run.** The request goes to the model.
3. **Settle.** The request ends. You pay the real cost, and the rest of the hold is free again at once.

This is why a key cannot pass its cap and your balance cannot go below zero, also when a hundred requests start at the same moment. A request that does not fit is refused before it is sent.

### An example

The prices and amounts here are made up to keep the numbers round. The model costs Rp 50.000 per one million input tokens and Rp 250.000 per one million output tokens. Your key has a cap of Rp 100.000 and has spent Rp 75.000, so Rp 25.000 is left. Your balance is larger than that. You send a request with `max_tokens` set to 8.000.

| Step | Calculation | Amount |
|---|---|---|
| High estimate of the input | 20.000 tokens × Rp 50.000 ÷ 1.000.000 | Rp 1.000 |
| The whole answer limit | 8.000 tokens × Rp 250.000 ÷ 1.000.000 | Rp 2.000 |
| **Held at the start** | | **Rp 3.000** |
| Real input | 6.000 tokens × Rp 50.000 ÷ 1.000.000 | Rp 300 |
| Real output | 1.200 tokens × Rp 250.000 ÷ 1.000.000 | Rp 300 |
| **Cost** | | **Rp 600** |
| Free again | Rp 3.000 − Rp 600 | Rp 2.400 |

While the request runs, other requests of this key can use Rp 22.000. When it has ended, the key has Rp 24.400 left.

The estimate of the input is high on purpose, because the exact number is known only to the model. When the model reports the real number at the start of the answer, we lower the hold at once.

### A long answer limit

Coding tools often ask for very long answers. The same key, again with Rp 25.000 left, now sends a request with `max_tokens` set to 64.000:

| Step | Calculation | Result |
|---|---|---|
| Most this request could cost | Rp 1.000 + 64.000 tokens × Rp 250.000 ÷ 1.000.000 | Rp 17.000 |
| Left for output | Rp 25.000 − Rp 1.000 | Rp 24.000 |
| Output that this could pay for | Rp 24.000 × 1.000.000 ÷ Rp 250.000 | 96.000 tokens |
| One third of it | 96.000 ÷ 3 | 32.000 tokens |
| **Answer limit that is sent** | the smaller of 64.000 and 32.000 | **32.000 tokens** |
| **Held** | Rp 1.000 + 32.000 tokens × Rp 250.000 ÷ 1.000.000 | **Rp 9.000** |

The request runs, and Rp 16.000 stays free for others. The header `x-blance-max-tokens: 32000` tells your program about the lower limit. Most answers are much shorter than their limit, so you will often not notice it. [Lowered answer limit](/docs/limits#lowered-answer-limit) has the exact rules.

### When a request is refused

A request needs enough for its input and an answer of 4.096 tokens, or less if you set a smaller limit. In the example that is Rp 1.000 + Rp 1.024 = Rp 2.024.

| What is left | Answer |
|---|---|
| Less than that under the cap | 402 [`api_key_spend_limit_exceeded`](/docs/errors#api_key_spend_limit_exceeded) |
| Less than that on the balance | 402 [`credit_balance_exhausted`](/docs/errors#credit_balance_exhausted) |
| Enough, but running requests hold it | 429 [`credit_reserved`](/docs/errors#credit_reserved). The SDKs wait and try again. |

A refused request costs nothing. To let more requests run on a small amount, set a lower answer limit.

### If the estimate was too low

It is rare, but a model can count more input than our estimate. If your key and balance have room, the hold is raised and you pay the real cost. If they do not, we stop the request with 402 [`input_larger_than_reserved`](/docs/errors#input_larger_than_reserved) and you pay nothing, or we carry the difference. You never pay more than your key's cap and your balance allow.

## What each ending costs

| How the request ended | What you pay |
|---|---|
| Complete answer | Input and output as the model reports them |
| Answer cut at its limit | Input and output, like a complete answer |
| Error before the first content of the answer | Nothing |
| The model broke off after the first content | Input, and the output written until then |
| You closed the connection | Input, and the output written until then, thinking included. [More about this](/docs/streaming#when-you-leave-a-stream) |
| You or we stopped it while it ran | Input, and the output written until then |
| The model declined to answer, and its maker does not charge for that | Nothing |
| A fault of our server | Nothing |
| Refused before it started | Nothing |

When the model does not report a count, we count the tokens ourselves. The page of the request then says **estimated**.

## Add credit

Open [Money](/app/money) and choose **Add credit**.

1. Choose an amount: {{ pay.packs }}, or any amount from {{ pay.min }} to {{ pay.max }}.
2. Choose how to pay. The page lists the ways you can use: QRIS, bank transfer to a virtual account, and e-wallets.
3. Pay. The credit is added when the payment is confirmed, and the page changes by itself.

You pay exactly the amount you choose, and exactly that amount is added. We pay the fee of the payment provider.

- There is a highest amount for any 24 hours. The page shows how much of it is left. Payments that still wait count, and so does a payment you have just cancelled, because it can still be paid.
- Only a few payments can wait at the same time. Finish or cancel one before you start the next.
- Every payment has an end time, shown on its page. Money that arrives later is still added.
- Crypto (USDT or USDC) is offered only where it is allowed, and not in Indonesia. You see it on the page only when you can use it. The smallest amount for crypto is {{ pay.crypto_min }}.

If the page shows **Contact us to buy credit**, payment on the site is switched off. Write to {{ support }}. We add the credit to your account.

### States of a payment

| State | Meaning |
|---|---|
| Waiting for payment | The money has not arrived yet. |
| Credit added | The credit is on your balance. |
| Expired | The time ran out before a payment arrived. If you paid late, the credit is still added when the payment reaches us. |
| Cancelled | You cancelled it. If a payment still arrives, the credit is added. |
| Failed | The payment could not be started or did not go through. No credit was added. |
| Being checked | Something does not match, for example the amount. We look at it by hand. |
| Closed | We checked it and closed it without adding credit. |
| Reversed, partly reversed | The credit of this payment was taken back, in whole or in part. |

## Top-up codes

A top-up code adds credit when you redeem it on [Money](/app/money). Spaces, hyphens and small letters do not matter. Each code works once.

## Gift credit

If your account began with gift credit from us, that credit works only with some models. As soon as you add credit, you can use all models.

## Refunds

Credit is not paid out in cash. If something went wrong with a payment or a charge, contact [support](/docs/support). We put mistakes right as credit. Where the law requires that we return money, we do it by bank transfer. The [terms](/terms) have the details.

## Check your spending

- [Requests](/app/requests) lists every request with tokens and cost, for a day, a key or a model.
- [Money](/app/money) has your statement: what came in, what was spent, what is left.
- We can send you a notice when your balance is low, when a key is near its cap and when it has reached it. Choose them under [Notices](/app/account/notices).
- The [Account API](/docs/account-api) gives the same numbers to your programs.
