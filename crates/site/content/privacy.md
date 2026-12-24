+++
title = "Privacy policy"
summary = "Which data we store about you, why and for how long, who receives it, and how you use your rights."
group = "Legal"
order = 2
updated = 2026-12-23
+++
{# DRAFT. A lawyer in Indonesia must check this text before the first customer signs up. Points for the lawyer stand in
   comments like this one, which are not shown on the page. Values the owner supplies: operator.company, operator.address,
   operator.registration. While one of them is empty, this page, the terms and sign-up must stay closed. #}

The short version: we store what we need to run your account and to work out what each request costs. We do not store the text of your requests or the answers. The text goes to the maker of the model you chose, or to the company that runs the model for it, usually outside Indonesia. We do not sell personal data, and we do not use your requests or answers to train models.

## 1. Who is responsible

{{ operator.company }}, {{ operator.address }}, is responsible for the personal data described here. Registration: {{ operator.registration }}. Write to {{ support }} with every question about your data.

This policy covers the website {{ site }}, the API at {{ api }}, the command line, the desktop app and the Telegram bot.

If you send personal data of other people in your requests, for example data of your own customers, you decide about this data. You are responsible for being allowed to send it.

{# Lawyer: for the content of requests, is the operator a processor for the customer, and is a data processing agreement
   needed? Must a data protection officer be named here? #}

## 2. What we store, why, and for how long

| Data | Why | How long |
|---|---|---|
| Account: user name, display name, e-mail address, country, person or company, your answer about ownership, language, time zone, and the versions of the terms and of this policy that you accepted | to run your account, and because some makers allow their models only in certain countries | until you close the account, plus 7 days |
| Password (only as a hash), the secret of two-factor sign-in, recovery codes (only as hashes) | sign-in | the same |
| Sign-ins and security events: time, IP address, country, browser | to protect your account and to show you where you are signed in | 90 days after the sign-in ends, or after the event |
| Unfinished sign-ups, codes and reset links | to confirm your e-mail address | 7 days after they expire |
| Keys: name, cap, allowed models and addresses, and the key itself in encrypted form, so that you can see it again | to check your requests | the key itself until you delete it, the name until the account is erased |
| Requests: time, key, model, endpoint, token counts, cost, duration, state, the program that sent it, request id | to work out the cost, for your list of requests, for support | 13 months, then only totals for each hour |
| IP address and country of a request | to stop misuse, and to check the country rules of the makers | 90 days |
| Refused requests: how many for each hour, key, reason and model, and the token count and possible cost of the newest one | so that you can see why a request was refused | 90 days |
| Payments: order number, amount, method, state, times, the reference of the payment company, and for crypto the notice you confirmed and the country of your connection | bookkeeping, and to answer questions about a payment | 10 years |
| Contact for a payment: e-mail address, and a phone number if the method needs one | the payment company needs it | until the account is erased |
| Messages from payment companies, with names and contacts masked | to prove what was paid | 400 days |
| History of your credit, and hourly totals of tokens and cost | bookkeeping | 10 years |
| Signed-in programs and personal tokens: name, what they may do, IP address, last use | to let you see and remove them | 90 days after they end |
| Telegram: your Telegram user id, language, chosen model and country | to connect the bot to your account | 90 days after you disconnect it |
| Telegram: the name of the Telegram account | to show you who wants to connect | until you select Allow or Refuse |
| Settings for notices, and the e-mails and notices we send you | to tell you about your account | the text is removed when the message is sent, the record of sending after 30 days |
| Your ID at a maker that asks for a profile of each customer, and whether the maker has blocked it | so that a ban by a maker concerns only one customer | until the account is erased; if the maker has blocked it, it stays, without your name |
| Notes of our support team about your case | to help you | the text until the account is erased |
| Your requests about personal data, and our answers | to answer in time, and to show that we did | our answer until the account is erased, the record of the request 10 years |
| Log of what our staff do in your account: time, member of staff, action, your account number | to check the work of our staff | 10 years |
| Access logs of our web server: IP address, address of the page, status, time | to find faults and misuse | 14 days |
| Backups of the database | to repair the service after a fault | 30 days |
| After a ban: a code made from your e-mail address or Telegram user id, from which the address cannot be read | so that a ban cannot be avoided with a new account | 3 years |
| After a welcome gift: a code made from your e-mail address, from which the address cannot be read | so that one address gets the gift only once | 1 year |

After your account has been erased, the records that stay (requests, payments, the history of your credit, the log of our staff) carry only an account number. Your name, your contacts and your IP addresses are removed from them. With the account number we keep the country and the day the account was created.

{# Lawyer: the law asks for a legal basis for each purpose (contract, legal duty, legitimate interest, consent). Please add a
   column or a paragraph. The 10 years follow Law 8/1997, article 11, and tax law, article 28(11). Is 3 years for the ban
   code acceptable? #}

## 3. What we do not store

- **The text of your requests and the answers.** They pass through our memory while the request runs. They are not written to our database, to our logs or to backups. The same is true for the page Try.
- **Conversations in the desktop app and the command line.** They are files on your own computer. We cannot read them.
- **Conversations with the Telegram bot** are kept only in the memory of the bot while the conversation goes on.
- **Your date of birth, an identity number or your home address.** We do not ask for them.
- **Sign-in details of your bank, card or e-wallet.** You enter them only with the payment company or your bank.
- The command line and the desktop app send no usage statistics.

## 4. Who receives data

### Makers of models

In this policy a **maker** is the company that offers a model, or the company that runs the model for it.

- The maker of the model you chose receives the content of your request: text, images, files, and the technical headers of your program that belong to its format.
- Anthropic and OpenAI also receive a code that stands for your account, so that misuse by one customer does not stop all customers. A maker that asks for a customer profile also receives your country. We do not send your name, your e-mail address or your IP address.
- **What makers keep.** Each maker handles the content by its own rules. Anthropic keeps requests and answers for 30 days for some models, and may check them for safety. On 23 December 2026 these are Claude Opus 5.6 and the Claude Fable models. For models of OpenAI we ask that answers are not stored for later use; its own rules for safety checks still apply.
- **Shared prompt cache.** Makers can keep the beginning of a request for a short time, so that the next request with the same beginning is cheaper and faster. For Claude models this cache is shared by all our customers. Nobody can read your text through it. But if somebody sends exactly the same beginning, a cached read shows that it was sent before. Do not rely on the cache to keep the existence of a text secret. For models of OpenAI we separate the cache by account.

{# Owner: before launch, name every company that receives requests, also one that only runs a model for its maker, its country, how long it keeps content, and a link to its privacy
   page. #}

### Payment companies

- Tripay or Duitku, for QRIS, bank transfer and e-wallets: your user name, the order number, the amount, your e-mail address, and a phone number if the method needs one.
- OxaPay, for crypto: the order number and the amount only.

### Other companies and authorities

- Cloudflare: carries the traffic to our site and our API, and sees IP addresses. On the pages for sign-up and password reset, and sometimes at sign-in, its bot check Turnstile runs in your browser.
- Our hosting company and the company that stores our backups.
- The company that sends our e-mails: your e-mail address and the text of the e-mails we send you.
- Telegram, if you connect the bot: the messages between you and the bot. Chats with bots are not end-to-end encrypted.
- Have I Been Pwned, when you choose a password: the first 5 characters of a hash of the password, to see if it is known from a data leak. Your password cannot be worked out from this.
- Authorities, when the law requires it.

{# Owner: name the hosting company, the backup storage and the company that sends the e-mails, with their countries. #}

### Outside Indonesia

Some of these companies work outside Indonesia, among them makers of models. When you use a model whose maker is abroad, the content of your request leaves Indonesia.

{# Lawyer, the main open question: on which ground may personal data be sent abroad (recognised country, standard clauses,
   consent), as long as the data protection authority has not published a list or clauses? Is a separate consent at sign-up
   needed? #}

## 5. Cookies

We use only cookies that the site needs. There are no cookies for advertising or statistics.

| Cookie | What for | How long |
|---|---|---|
| `__Host-session` | keeps you signed in | at most 30 days |
| `__Host-pre` | protects the forms before you sign in | 1 hour |
| `__Host-known` | remembers that you have signed in with this browser before, so that wrong passwords from strangers do not lock you out | 180 days |
| `__Host-flash` | carries one message to the next page | 60 seconds |
| `theme`, `docs_lang` | remember light or dark, and the language of the code samples | 1 year |

Fonts, pictures and the logos of payment methods come from our own server. The page of a payment company sets its own cookies.

## 6. Your rights

Under Law 27/2022 on Personal Data Protection, and from 16 January 2027 also under Government Regulation 33/2026, you can:

- know which data we have about you, and get a copy;
- have wrong data corrected;
- have your data erased, as far as we do not have to keep it by law;
- restrict what we do with your data, or object to it;
- withdraw a consent that you gave.

### How to use your rights

- **Copy:** on the page Account, select Export. You get a file with your account, your keys without their secrets, your usage, your payments and your security events.
- **Correction:** change your name and your e-mail address on the page Account. For your country, write to us.
- **Erasure:** close the account on the page Account. After 7 days your personal data is erased. If you sign in before that, the account stays open. If a payment is still open, we wait until it is finished. If there is still credit and you did not give it up, our team looks at it first. Backups that still contain the data are deleted within 30 days after that.
- **Everything else:** write to {{ support }}, best from the e-mail address of your account. We may ask for a proof that you are the owner of the account.

We answer within 3 × 24 hours after your request. For a copy, the time starts when we have checked who you are. If we refuse a request, we tell you why.

{# Lawyer: check the date and the articles of Government Regulation 33/2026; it was read only in summaries. Complete the list of rights (automated decisions, compensation, moving data to another service) and name the
   authority for complaints. In autumn 2026 the authority did not exist yet. Note that a key found in public is stopped
   automatically. #}

## 7. Security, and what happens after a breach

- Traffic between you and us is encrypted. Passwords are stored as hashes. Keys, e-mail addresses and the secrets of two-factor sign-in are encrypted in the database, and the master key is not part of the backups.
- Staff cannot see your keys or your password. What staff change in accounts is written to a log in which no line can be changed without being noticed.
- No system is completely safe. If you think that your account was misused, write to {{ support }} at once.

If personal data gets out or is lost, we tell the people concerned and the authority in writing within 3 × 24 hours after we are certain of it. We write to the e-mail address of your account: which data it was, what happened, what we do about it and what you can do.

## 8. Age, changes and contact

- The service is for people aged 18 or older. We do not knowingly store data of children. If you know of such a case, write to us and we erase it.
- When we change this policy, we change the date at the top. For important changes we send you an e-mail before they apply.
- Contact: {{ support }}, or by post {{ operator.company }}, {{ operator.address }}.
