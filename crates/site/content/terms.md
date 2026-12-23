+++
title = "Terms of service"
summary = "The rules for using the API, your keys and your credit: what you pay, what we do, and what is not allowed."
group = "Legal"
order = 1
updated = 2026-12-23
+++
{# DRAFT. A lawyer in Indonesia must check this text before the first customer signs up. Points for the lawyer stand in
   comments like this one, which are not shown on the page. Values the owner supplies: operator.company, operator.address,
   operator.registration. While one of them is empty, this page, the privacy policy and sign-up must stay closed. #}

These terms are the agreement between you and {{ operator.company }} ("we") for the use of {{ brand }}. You accept them when you create an account. The version you accepted and the time are stored with your account.

## 1. The service

- {{ brand }} is a prepaid gateway to AI models. You send a request to us, we pass it to the maker of the model you chose, and we return the answer to you. The models belong to their makers, not to us.
- The service includes the API at {{ api }}, the website {{ site }}, and the command line, the desktop app and the Telegram bot where we offer them.
- The service is run by {{ operator.company }}, {{ operator.address }}. Registration: {{ operator.registration }}.
- In these terms, **credit** is the prepaid amount in rupiah on your account, **balance** is the credit you have left, a **key** is an API key you create, a **cap** is the most a key may spend, and a **maker** is the company that offers a model, or the company that runs the model for it.

{# Lawyer: does the operator need the registration as a private electronic system operator (Ministerial Regulation 5/2020)
   before launch, and must its number stand here? #}

## 2. Your account and your keys

- You must be at least 18 years old. If you sign up for a company, you must be allowed to act for it.
- The information you give must be true: your e-mail address, your country, whether you are a person or a company, and the answer about ownership in section 4. Tell us when it changes.
- You are responsible for everything done with your account and your keys. Keep your password and your keys secret.
- Every key has a cap, and you choose it. **If somebody else uses your key, you pay for that use, up to the cap of the key and your balance.** A cap for a day, a week or a month starts again with each period, at 00:00 WIB.
- If you think that somebody has used a key or your account, pause or delete the key at once, change your password, and write to {{ support }}.
- We may stop a key without asking you first when it has appeared in public or is being misused. We tell you by e-mail.

## 3. Credit, prices and payment

### What a request costs

- The service is prepaid. Each request is paid from your credit at the price that is valid when the request starts. Prices and costs are in rupiah. The current prices are on the page [Models and pricing](/docs/models).
- Prices can change. A new price never changes the cost of a request that started before it.
- Before a request runs, we hold the most it can cost from the key and from your balance. When the request ends, you pay the cost and the rest is returned.
- A request can never take more than the cap of its key allows, or more than your balance.
- If the key or the balance cannot pay for the answer limit you asked for, we may send the request with a lower limit. The answer can then end earlier. If even that does not fit, the request is refused and costs nothing.
- The cost follows the token counts that the maker reports. The hidden thinking of a model counts as output.
- If an answer breaks off, or you disconnect before it ends, you pay for the input and for what was written until then. If the maker reports no count, we count the tokens ourselves. The receipt then says that the cost is estimated.
- A request that fails before the answer begins costs nothing. A request that is lost because our own server failed costs nothing.
- A maker can refuse to answer a request because of its content. Some makers charge for such an answer, and then it is charged to you as well.

### Adding credit

- You add credit on the page Money: choose an amount and pay online, or redeem a top-up code from us. The smallest and the largest payment, the most you can pay in 24 hours and the number of unpaid payments you may have are shown there or in the message when you pass one of them. When online payment is not available, write to us.
- Online payments are handled by payment companies: Tripay or Duitku for QRIS, bank transfer and e-wallets, and OxaPay for crypto. Their own terms apply to the payment. We never receive the sign-in details of your bank, card or e-wallet.
- You pay exactly the amount shown when you start the payment, and the same amount is added as credit. We pay the fees of the payment company.
- Credit is added when the payment company has confirmed the payment to us. An unpaid payment ends after the time shown with it. If the right amount still reaches us later, we add the credit. If something does not match, we check the payment by hand first. For crypto the next point applies.
- Crypto is offered only where we may offer it. It is not offered in Indonesia. You confirm a notice before you pay. Send the exact amount, on the network shown, before the time ends. A payment that is late, too small or on another network can be lost, or can be added only after we have checked it by hand. Credit bought with crypto is not paid back in crypto.
- If we give you free credit, it can be used only for some models until you have added other credit.

### Refunds and corrections

- Credit is not paid out in cash. If something went wrong with a payment, for example you paid twice, write to us. We check it with the payment company and put it right as credit on your account. Where the law requires that we return money, we do it by bank transfer.
- If a payment is reversed after its credit was added, or if credit was added by mistake, we may take this credit back. This never takes your balance below zero. We tell you by e-mail.

{# Lawyer: (a) article 18(1) letter c of the Consumer Protection Law (8/1999) forbids a standard clause by which the seller may
   refuse to return money that was paid. Does "Credit is not paid out in cash" hold, also when an account is closed or when we
   end the service? If not, please give a wording that does.
   (b) may credit expire? This draft says nothing, so it does not expire. (c) does the prepaid credit fall under the rules of
   Bank Indonesia for electronic money, although it can only be spent here? (d) is VAT included in the amount, and what must the
   receipt show? (e) may prices change without notice in advance? #}

## 4. What you may not do

- Do not use the service to break the law or to harm people.
- Follow the usage rules of the maker whose model you use. They apply to your requests as well. If you offer a product that uses the service, make sure that your own users follow them too.
- Do not try to get around safety measures, limits, caps or a ban, for example with a second account.
- Do not attack the service, overload it on purpose, or try to reach the data of other customers.
- Do not sell access to the service in a way that hides who really uses it.
- Some makers allow the use of their models only in certain countries. You may not use such a model while you are in a country that the maker does not support, or for a company that has its seat there or is owned 50% or more by people or companies from such countries. We ask about this at sign-up, and we check the country of each request.

If you break these rules, we may refuse requests, stop keys, or put your account on hold. If a maker bans you, we must stop your access to its models.

{# Lawyer and owner: link the usage rules of each maker that is sold, and check whether the maker requires its own words here.
   The rule on ownership follows the policy of Anthropic of 12 November 2026. Selling models needs the maker's written approval. #}

## 5. Your content and the answers

- What you send and what you receive belongs to you, as far as the law allows. We claim no rights to it.
- We pass your request to the maker of the model you chose. We do not store the text of requests and answers, and we do not use them to train models.
- Some makers keep requests and answers for a time, for some models 30 days, and may check them for safety. The [privacy policy](/privacy) says which data goes where.
- **Answers can be wrong.** They can be incomplete, out of date or misleading, even when they sound certain. Check facts before you rely on them, above all in questions of health, law, money or safety.

## 6. Limits and availability

- An account may send up to {{ limits.per_minute }} requests a minute and run {{ limits.running }} at the same time. Both numbers are lower until your first payment. The page [Limits and timeouts](/docs/limits) has all limits.
- We work to keep the service running, but we do not promise that it always runs. It depends on the makers, on networks and on payment companies that we do not control.
- We may pause the service, a model or an endpoint for maintenance or to protect customers. Makers can change or end a model, and then we must do the same.
- The service is provided as it is. We give no guarantee that it fits a certain purpose.

## 7. Liability

- As far as the law allows, we are not liable for indirect losses, such as lost profit or lost data.
- As far as the law allows, everything we owe you for one claim is limited to the amount you paid us in the three months before the claim arose.
- Nothing in these terms limits a right that the law does not allow us to limit.

{# Lawyer: the limit of three months comes from the earlier draft. Please check it against the Consumer Protection Law. #}

## 8. Closing an account

- You can close your account at any time on the page Account. Your keys and all sign-ins stop at once. For 7 days you can come back by signing in. After that the account is erased. If a payment is still open, we wait until it is finished.
- When you close the account, the page shows your balance and asks you to give it up. If you do not agree and there is still credit, our team looks at it before anything is erased.
- We may put an account on hold when these terms are broken, when the law requires it, or when the account is a danger to the service or to others. Your keys stop, and you cannot sign in. Your balance stays as it is while the account is on hold. Write to {{ support }} if you think that this is a mistake.
- If an account was closed because of misuse, or a maker banned it, we keep a code made from its e-mail address or its Telegram account for 3 years, so that the ban cannot be avoided with a new account.
- Payment records and the history of your credit stay for 10 years, without your name, as the [privacy policy](/privacy) explains.

{# Lawyer: what must happen to the credit when we close an account, with and without a fault of the customer? #}

## 9. Changes and contact

- We may change these terms. We tell you by e-mail what changes and from which day the new terms apply. If you do not agree, stop using the service and close your account before that day.
- Write to {{ support }} with every question about these terms. Our postal address is {{ operator.address }}.

{# Lawyer: article 18(1) letter g of the Consumer Protection Law (8/1999) forbids a standard clause that binds the consumer to
   new or changed rules made by one side while the service is used. Does this section hold, and the sentence "If you agree, you
   do not have to do anything" in the e-mail terms_changed? If not, please give a wording that does.
   How many days before the change must the e-mail arrive? Which law and which court apply? Is an Indonesian version
   required, and which version counts when they differ? #}
