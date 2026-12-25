# Runbook

For the owner. You do not need to be a programmer; you need to copy commands carefully and read what comes back.

> [!CAUTION]
> ## 🟥 NEVER run `tailscale funnel` on the server
> It puts the operators' console, with all money and all customers, on the open internet.
> If somebody did it: `sudo tailscale funnel reset`, then change your operator password (console, your name, **Change the password**),
> then read **What operators did** in the console. `sudo blancectl verify` shows a fault for as long as funnel is on.

How to read this book:

- `This` is typed on the server, unless a line says "on your own computer".
- **This** is a word that you see in the operators' console. "This" in quotation marks is a word on somebody else's website; those
  sites move their menus now and then, so look for the word when the path has changed.
- Every page of the console has its name in **Find or do**, at the foot of the menu: type it, or a customer, and press Enter.
- `<this>` is replaced by your own value, without the pointed brackets.
- `sudoedit` opens a small editor. Change the text, then Ctrl-O and Enter to save, Ctrl-X to leave.
- When a command fails it says what is wrong and, after "Next:", what to do. Do that first, then look here. When it names a part of this book:

  | It says | Look in |
  |---|---|
  | "runbook, client releases" | [15](#15-programs-for-customers) |
  | "runbook, data got out" | [13.2](#132-data-got-out-72-hours), and [12.5](#125-a-key-was-stolen) for the machine |
  | "runbook, disk full" | [12.1](#121-the-disk-is-full) |
  | "runbook, old gateway" | [9.4](#94-customers-of-the-old-gateway-once) |
  | "runbook, resale approval" | [3.1](#31-the-approval-comes-first) |
  | "runbook, rotations" | [11](#11-changing-secrets) |
  | "runbook, test key" | [2.10](#210-the-first-model-and-your-own-first-request), step 4 |

*In a hurry?* Something is broken: [section 12](#12-something-is-wrong). A key was stolen: [12.5](#125-a-key-was-stolen).
The machine is gone: [section 10.3](#103-a-new-machine). Stop everything now: console, **Find or do**, **Stop all model requests**.

| | | | |
|---|---|---|---|
| [1 What runs here](#1-what-runs-here) | [2 Day 0](#2-day-0) | [3 Model makers and prices](#3-model-makers-and-prices) | [4 Every day](#4-every-day) |
| [5 Customers](#5-customers) | [6 Payments](#6-payments) | [7 Crypto](#7-crypto) | [8 Mail and Telegram](#8-mail-and-telegram) |
| [9 New versions](#9-new-versions-and-changed-settings) | [10 Backup and restore](#10-backup-and-restore) | [11 Changing secrets](#11-changing-secrets) | [12 Something is wrong](#12-something-is-wrong) |
| [13 Personal data](#13-personal-data) | [14 Incident form](#14-incident-form) | [15 Programs for customers](#15-programs-for-customers) | [16 The checks](#16-the-checks-of-verify) |

## 1. What runs here

```
customer ─► Cloudflare ─► tunnel ─► nginx ─► the server ─► maker of the model
you ─► your tailnet (private network) ─► nginx ─► the server, operators' console
```

One machine at Oracle. No door of it is open to the internet: the tunnel and Tailscale call out by themselves. The server, two
copies of nginx, the tunnel and, if you want, the Telegram bot run in Docker. `blancectl` is the one command for all of it.

| Folder on the server | What is in it |
|---|---|
| `/opt/blance/.env` | settings and secrets, the only place for them. Only root may read it (mode 0400). It is *not* in the backup: keep a copy in your password manager, and a new one after each change |
| `/opt/blance/data/` | the database: customers, money, keys. Never open or copy it by hand |
| `/opt/blance/journal/` | what was closed or deleted since the last backups. A restore needs it |
| `/opt/blance/backup/` | the nightly copies of 14 days, sealed |
| `/opt/blance/logs/` | visits: the website 14 days, the console 90 days |

Changes to money, prices, models, customers and texts are made in the console and hold within a second. Changes in `.env` need
`sudo blancectl deploy --same` afterwards.

*Never on this machine*, whatever a guide on the internet says:

- A container that opens a port to everybody, such as `docker run -p 80:80 …`: Docker does it past the firewall. If you must, `-p 127.0.0.1:8088:80`.
- Traefik or another proxy beside nginx. The two copies of nginx are the only ones.
- A version such as `latest`. Every `*_PIN` line in `.env` keeps its `@sha256:…`.

`make help` in `/opt/blance` lists the same commands in a shorter form: `make status` is `sudo blancectl status`.

## 2. Day 0

From an empty machine to the first paid request. Plan half a day for the steps, and one to two weeks for the answers of others (2.1).

### 2.1 Accounts to open

Prices of December 2026, without tax. Look again before you decide.

| Account | What for | Cost | How long it takes |
|---|---|---|---|
| Oracle Cloud | the machine | nothing within the free allowance (2 processors, 12 GB, 200 GB disk); a card is needed | a day |
| A domain | your address | about USD 10 to 15 a year | minutes |
| Cloudflare | domain, tunnel, protection | the free plan is enough | an hour until the domain has moved |
| Tailscale | your private way to the console | the free plan is for private use only; for a business about USD 8 a person and month | minutes |
| GitHub, plan Pro | builds and signs each version | about USD 4 a month. The free plan has no protected secrets for a private repository. Building time is included up to a monthly allowance | minutes |
| A mail provider with SMTP | codes, receipts, alerts | often free up to 100 to 300 mails a day | a day, because it checks your domain |
| Storage, for example Cloudflare R2 | the second place for backups | free up to 10 GB | minutes |
| *A model maker* | what you sell | you pay for what customers use | *weeks: it must allow resale in writing (3.1). Ask today* |
| Tripay or Duitku | payments in rupiah | nothing to open; a fee on each payment | days, with identity card and tax number |
| A monitor, for example UptimeRobot | tells you when the site is down | a free plan is enough | minutes |

Also ask a lawyer to read the terms and the privacy policy before you sell. They are the files `terms.md` and `privacy.md` in `crates/site/content`; the remarks for the lawyer stand in them between `{#` and `#}` and never appear on the page.

### 2.2 Three papers

Three keys must exist on paper, away from the machine and away from each other's only copy. Without them a lost machine means a lost business.

| Paper | Opens | Where it comes from |
|---|---|---|
| Master key | everything sealed in the database: customers' keys, addresses, makers' keys | shown in step 2.7 |
| Backup key, begins with `AGE-SECRET-KEY-1` | the nightly copies | shown once in step 2.7 |
| Release key, the file `release.key` | puts a new version on the server | you make it in step 2.6 |

### 2.3 Oracle: the machine

1. Upgrade the account: "Billing & Cost Management", "Upgrade and Manage Payment", "Pay As You Go". The free allowance stays free. A
   machine of a free account can be taken back when it has little to do (12.8). Your bank may show a reservation on the card for some days.
2. "Billing & Cost Management", "Budgets": a budget of USD 1 with an alert. Then you hear of every cost at once.
3. "Compute", "Instances", "Create instance": image *Canonical Ubuntu 24.04*, not one with "Minimal" in its name, shape `VM.Standard.A1.Flex` with *2 OCPU and 12 GB*, boot volume
   100 GB, your public SSH key. If it says "Out of capacity", try again at another hour or in another availability domain.
4. A fixed address: the instance, "Networking", its VNIC, "IPv4 Addresses", "Edit": first "No public IP", save, then "Reserved public IP", new. Write the
   address down. Tripay will only accept this one.
5. The instance, "Instance metadata service", "Edit": "Version 2 only".
6. Leave the firewall rules of Oracle alone. We open no port.

You should see: `ssh ubuntu@<address>` gives you a line that ends with `$`.

### 2.4 Cloudflare: domain and tunnel

1. Add your domain and choose the free plan. At the shop where you bought the domain, enter the two name servers that Cloudflare shows.
   Go on when Cloudflare says "Active".
2. "Zero Trust", "Networks", "Tunnels", "Create a tunnel", type "Cloudflared", any name. The next page shows commands: *do not run them*. Copy only the
   long text that begins with `eyJ`. That is the tunnel token.
3. In the same tunnel add two addresses ("Public hostname", in newer menus "Published application routes"), both of type HTTP:

   | Subdomain | Domain | Path | URL |
   |---|---|---|---|
   | `api` | your domain | empty | `edge-proxy:80` |
   | empty | your domain | empty | `edge-proxy:8080` |

   Mind the two different ports. If Cloudflare says that a record exists already, delete that one under "DNS": it comes from the shop of the domain. Never add a third address to anything else
   of the machine.
4. Set these for the domain:

   | Where | Set | Why |
   |---|---|---|
   | "SSL/TLS", "Edge Certificates", "Always Use HTTPS" | on | a key must never travel openly |
   | "Network", "IP Geolocation" | *on* | without the country no model is served |
   | "Security", "Bots", "Bot Fight Mode" | *off* | it stops programs, and your customers are programs |
   | "Security", "Settings", "Browser Integrity Check" | off | the same |
   | "Security", "Settings", "Security Level" | never "I'm Under Attack" | the same |
   | "Speed", "Rocket Loader"; "Scrape Shield", "Email Address Obfuscation" | off | they change our pages, and our pages forbid that |
   | "DNS", a record `www`, type AAAA, address `100::`, orange cloud | add | without it the next line does nothing |
   | "Rules", a redirect from `www.<domain>` to `https://<domain>` | on | one address, one sign-in |

5. "Security", "WAF", "Custom rules": when "URI Path" starts with `/api/pay/webhook/` and the method is POST, "Skip" everything. Payment providers call there
   and cannot solve a puzzle. The server itself checks each call.

*Never* put Cloudflare Access in front of `api.<domain>`: no customer's program could sign in there.

### 2.5 Tailscale: your private way in

1. Make a tailnet. On "DNS" switch on "MagicDNS" and "HTTPS Certificates".
2. Install Tailscale on your own computer and phone, and sign in there.
3. The machine joins in step 2.7. Do the rest of this list after that. "Machines", the server, "Disable key expiry". Otherwise you are locked out after some months.
4. "Access controls": take away the rule that allows everything, and put the rules from `/opt/blance/host/tailscale-acl.hujson` there. Write the name that you sign in to Tailscale with in all three
   places, and the address of the server (`tailscale ip -4` on the server). They let only you reach the console (port 8443) and the command line (port 22).

### 2.6 GitHub: the first version

1. On your own computer, make the release key: `minisign -G -W -s release.key -p release.pub`. (minisign: `brew install minisign`, `sudo apt install
   minisign`, or `winget install jedisct1.minisign`.) Print `release.key` and keep the file offline.
2. Put the code into a *private* repository. "Settings", "Environments", "New environment", name `release`; "Deployment branches": only `main`; add the secret
   `RELEASE_KEY` with the whole content of `release.key`.
3. Push to `main`. "Actions", workflow `image`: it checks, builds and signs. That can take more than an hour; GitHub writes a mail if it fails. Then open the run:
   under "Release" stands `make deploy DIGEST=sha256:…`. Copy the part from `sha256:` to the end. That is the digest, and it names this version.
4. Two tokens for the machine, at "Settings" of your own account, "Developer settings", "Personal access tokens". Write into your calendar when they end.

   | Token | May | For |
   |---|---|---|
   | "Fine-grained tokens" | only this repository, "Contents": "Read-only" | the copy of the code in 2.7. A week is enough |
   | "Tokens (classic)" | only `read:packages` | each new version. Without it no deploy works |

You should see: a green tick, and a package `blance` under "Packages".

### 2.7 Prepare the machine

On the server:

```bash
git clone https://github.com/<owner>/<repository>.git ~/kit
sudo RELEASE=sha256:<the digest> bash ~/kit/deploy/host/bootstrap.sh
```

GitHub asks for your name and a password: the password is the first token of 2.6.

The script says what it does, step by step. It can be started again at any time and changes only what is missing. First it shows the master key (below). Then it asks for:

- your domain and the tunnel token (2.4),
- the address of the image, `ghcr.io/<owner>/blance`, in small letters, and the release public key: the last line of `release.pub`,
- the public backup key. Press Enter if you have none; it comes below,
- whether it may add firewall rules. Read them, then type `yes`.

*It shows the master key until you have typed the fingerprint from the paper, and never again.* Write both down first: the key and its fingerprint.

*It stops once* and says that the image could not be loaded, because your package is private. Type `sudo docker login ghcr.io`, your GitHub name, and as the password the second token of
2.6. Then type the same line again; the script asks only for what is still missing.

At "Tailscale" it shows an address: open it in a browser and let the machine join. Then finish 2.5, points 3 and 4. The list of what is left at the end of the script is the rest of this section.

Now the backup key, and the rest of the settings:

```bash
sudo blancectl env new-backup-key     # write the private key on paper; copy the public one
sudoedit /opt/blance/.env             # BACKUP_AGE_RECIPIENT=..., RESERVED_PUBLIC_IP=..., OPS_EMAIL=..., mail (section 8)
sudo blancectl env check
```

You should see: "The settings are complete". Warnings may stay for now; they name what is still open.
Copy the whole of `/opt/blance/.env` into your password manager.

### 2.8 Start

```bash
sudo blancectl init
sudo blancectl deploy sha256:<the digest>      # two or three minutes. Later ones take 5 more, in which it watches
sudo blancectl status
sudo blancectl server operator invite <your name>
sudo blancectl ops-url
```

`operator invite` prints an address that works for 30 minutes and only inside your tailnet. Open it, choose a password of at least 15 characters, scan the picture with an
authenticator app, and print the recovery codes.

You should see: the page **Today** with a list of what is missing. From now on this list leads you. `https://<domain>` shows the website.

Prove the papers now, while they are in your hand:

```bash
sudo blancectl env confirm-master-key
sudo blancectl env confirm-backup-key
```

### 2.9 Say who you are

**Service**, **Settings**, **Who runs this**: company, address, registration, privacy contact. Below it, **Name and contacts**: the support address. They
appear in the terms, the privacy policy and in mails. Until all are filled in, nobody can sign up. Under **Price helper** write what a dollar costs you in rupiah today.

Then **Settings**, **Mail**, **Send a test mail** (section 8 if mail is still off).

### 2.10 The first model and your own first request

1. Add a maker, a model and a price: section 3. You need an account there with some credit, and its key.
2. Make an account for yourself: **Customers**, **New customer**, with a user name and your own mail address. The next page shows a link, once. Open it in a private browser window, choose a password, sign in, type the code that comes by
   mail, and answer the questions. (No code? Mail has to work first: 8.1.)
3. Back in the console, on the page of the customer, **What you can do**, **Make an internal account**. An internal account may use a maker before its approval is
   recorded. Then **Add credit**, for example Rp 20.000.
4. As that customer, on the website: **Keys**, make a key named `verify` with a cap of Rp 10.000 for each month.
5. Put it into `/opt/blance/.env` as `VERIFY_API_KEY`, with a cheap model as `VERIFY_MODEL`, then `sudo blancectl deploy --same`. From now on every new version must
   answer a real question before customers reach it.

You should see on the website, under **Requests**, a line for each question with its cost.

### 2.11 Money, alarms, second place

1. Payments, first in the sandbox: section 6.
2. Alarms on your phone: section 8.3. Until then nobody tells you that something broke.
3. The second place for backups: section 10.1.
4. A monitor from outside: two addresses, `https://<domain>/healthz` must answer 200, and `https://api.<domain>/v1/models` must answer 401 (that is right: no key, no list).
5. Open the first backup with the paper: `sudo blancectl drill --key-file /dev/stdin` (10.2).
6. `sudo blancectl verify`

You should see: no FAIL below number 30. From 30 on they are things that only you can do, and the approval of the maker may take weeks. WARN is a remark. After "do:" each line says what helps.
Now copy `/opt/blance/.env` into your password manager again: much has come into it since 2.7.

### 2.12 Close the last door

When you have reached the server through Tailscale for a day without trouble (`ssh ubuntu@blance` from your own computer):

1. `sudo passwd ubuntu`, a long password into the password manager. It is only for the emergency screen of Oracle.
2. From a *Tailscale* session: `sudo bash /opt/blance/host/close-public-ssh.sh`. It refuses when it would lock you out.
3. Oracle, "Networking", your network, "Security Lists": delete the rule for port 22.

*If you ever lock yourself out:* Oracle, the instance, "Console connection", "Launch Cloud Shell connection". Sign in as `ubuntu` with that password, then
`sudo bash /opt/blance/host/close-public-ssh.sh --reopen`, and put the rule for port 22 back.

### 2.13 Before the first customer

- [ ] The maker's written approval is recorded in the console (3.1).
- [ ] A lawyer has read terms and privacy policy, and the companies that see customers' data (host, mail, backups, makers) are named in the policy. Changed
      texts appear with a new version: push, then 9.1.
- [ ] Payments are in production, and you have paid the smallest amount once yourself with each way to pay (6.3).
- [ ] No payment provider is in the sandbox any more.
- [ ] A restore was tried on another machine (10.3). First type `sudo blancectl down` on this one: *both would answer at your address*. The four lines
      of the continuous copy (10.1) may stay in the `.env` of the other one: that is how you try it. After its restore the other one writes into the same bucket. So afterwards delete it *first*, then give the reserved address back, repeat points 3 and 4 of 2.5, and type
      `sudo blancectl up` here: with that the bucket has the state of this machine again. A second machine costs a few cents an hour.
- [ ] The three papers are in two different places.
- [ ] `sudo reboot` once at a quiet hour: a few minutes later everything runs by itself, and `sudo blancectl verify` is good.

## 3. Model makers and prices

### 3.1 The approval comes first

Most makers forbid reselling unless they allow it in writing. Paying for your account with them is not enough. Write to their sales team: who you are, that you sell prepaid access through your own
website to customers in these countries, and that you ask for express approval to resell. Keep the answer.

Until an approval is recorded in the console, customers cannot use this maker. Only your own internal accounts can. Do not record one that you do not have: a ban at the maker would hit
all your customers at once.

### 3.2 Add a maker

**Service**, **Providers**, **Add a provider**. Choose the maker from the list, or **Another one** for any service that speaks the format of Anthropic or OpenAI. Then the page of the maker
leads you through what is missing:

1. *The key.* Make one at the maker, for this server only, in an account that you opened and pay there yourself. *Never a shared account, a trial, or one bought from somebody else*: it
   can be closed any day, with all your customers on it. Set a monthly limit there too. It is stored sealed, and nobody can read it again.
2. *Countries.* Compare the list with the maker's own page and write the date of that page. A star means that the maker has no rule. Empty means that nobody is served. The same list counts for
   your internal accounts, and for the machine itself: without the country of its Oracle region, checks 03 and 04 of `verify` fail.
3. *The models.* **See what they offer** asks the maker for its list. Tick only what you want to sell. New models are switched off.
4. *The price*, for each model, and **Change who can use it**: 3.3.
5. **Switch … on**, then test it: **Send one small request for**. The answer stands above the page.
6. *The approval*: **Record where it allows resale**, its number and date, and in the note who decided it. This is the step after which customers are served.

### 3.3 Set a price

**Service**, **Models and prices**, the model, **Set a new price**, **From dollars**. Fill in the maker's price for a million tokens, what a dollar costs you today, and your markup in percent. For known models
the dollar prices are filled in: compare them with the maker's page.

- The rate counts once, now. When the dollar moves, your price stays. Look at it once a month under **Money**, **Margin**.
- Your markup must also pay the fee of the payment provider, tax, and refunds.
- The console warns when a price is below your cost.
- A price can begin later. Requests that run keep their price.

Then, for the model, **Change who can use it**, **Served**. Now it is on the website.

### 3.4 Take a model or a maker away

To end sales in time: the model, **Change the model**, a day under **Switched off by its maker**. Customers see the day in the list.
At once: the model, **Change who can use it**, **Off**; or, with an end for running requests too, **Stops**, **A model**.

## 4. Every day

Open **Today**. It takes a minute.

- **Nothing needs you.** Close it again.
- Otherwise the list stands in the order of importance, and each line has one link to the place where it is repaired.

| When | What |
|---|---|
| Each day | **Today**. Answer customers' mails |
| Each week | **Money**, **Payments**: compare the last days with the payment provider's own page |
| Each month | **Margin** and the price of the dollar; `sudo blancectl status`, and `sudo reboot` at a quiet hour if it asks for it; the maker's invoice against **Provider cost** |
| Each month too | open a backup with the paper: `sudo blancectl drill` (10.2) |
| Every three months | look through **Operators**: who should not be there any more? |
| Each year | domain and cards: are they still valid? Terms: still true? |

*People who help you*: **Operators**, **Invite an operator**, as staff. Staff can read, decide payments, add up to Rp 1.000.000 of credit a day, stop a key, an account, a model or a maker, and end such a stop when it was their own. They cannot take
credit, change prices or settings, or see any secret. When somebody leaves: **Operators**, **Switch off**, on the same day.

## 5. Customers

**Find or do**, at the top of every page, takes a user name, a complete mail address, an order number, the number of a request, or something you want to do. Every change asks for a note. The note stays.

| The customer says | Do |
|---|---|
| "I paid, but there is no credit" | **Money**, the payment, **Ask again**. If the provider says paid, the credit is there at once. No such payment: **Unknown payments** (6.4) |
| "I forgot my password" | they do it on the website, "Forgot password". Nobody of the house can set one |
| "I lost my phone with the codes" | recovery codes first. None left: the page of the customer, **What you can do**, **Remove a lost second factor**. It takes 72 hours, and the owner of the mailbox can stop it. That is on purpose |
| "My key was stolen" | they pause it on the website. If they cannot: the page of the customer, **Stop** beside the key |
| "A request cost too much" | the page of the request shows each part of the price. A fault of ours: **Add credit**. They do not see your note, so answer their mail too |
| "Give me my money back" | 6.5 |
| "Delete my account", "What do you know about me?" | section 13. The law gives 72 hours |

*Somebody abuses the service* (a maker complains, stolen cards, attacks): on the page of the customer, **Put on hold**. All keys stop at once, the balance stays, the customer reads your reason. **End the hold** makes everything as before.

*Somebody without the website* (a company that pays by invoice): **New customer**, then **Add credit** when the money is there, with the invoice number in the note.

**Top-up codes** for a meetup or a partner: **Money**, **Top-up codes**, **Make codes**. They are shown once. Whoever has one has the money: send them like money.

## 6. Payments

One provider for rupiah: Tripay or Duitku. The credit is added by itself, once, after the provider has confirmed the payment to our own question. A message that only claims a payment adds nothing.

> [!WARNING]
> *The sandbox adds real credit for play money.* While a provider is in the sandbox on your real site, anybody who can order can get credit for nothing. Close sign-up meanwhile (**Settings**, **New accounts**),
> keep it short, and take back every credit of that time afterwards.

### 6.1 Tripay

1. Register at tripay.co.id. The sandbox can be used while they check you.
2. In the sandbox, your merchant:
   - callback address `https://<domain>/api/pay/webhook/tripay`, without `www`,
   - whitelist: the reserved address of the machine (2.3),
   - switch on QRIS, virtual accounts and e-wallets. *Never cards or pay-later*: they can be taken back after the credit is spent.
3. In `/opt/blance/.env`: `PAY_PROVIDER=tripay`, `TRIPAY_MODE=sandbox`, `TRIPAY_MERCHANT_CODE`, `TRIPAY_API_KEY`, `TRIPAY_PRIVATE_KEY`. Then `sudo blancectl env check` and `sudo blancectl deploy --same`.
4. Buy Rp 50.000 as your own customer with QRIS. In Tripay's sandbox open the payment, "Ubah Status Pembayaran", "PAID", and tick "Kirimkan Callback".

You should see: the page of the payment changes to "Credit added" by itself, and the money stands in the statement. Also let one payment expire and cancel one.

### 6.2 Duitku

The customer chooses the way to pay on Duitku's page, not on ours.

1. Register at duitku.com, make a project in the sandbox, copy merchant code and API key. There is no callback address to enter; we send it with each payment.
2. In `.env`: `PAY_PROVIDER=duitku`, `DUITKU_MODE=sandbox`, `DUITKU_MERCHANT_CODE`, `DUITKU_API_KEY`. Check and deploy as above.
3. Pay once with the demo page from Duitku's own documentation.
4. Ask Duitku's support to switch cards and pay-later off for your project.

### 6.3 From sandbox to production

1. The provider wants to see: prices in rupiah, terms, a contact, a working site. Tripay refuses shops that also offer crypto, so keep crypto off while it looks.
2. When it has approved you, copy the *production* values into `.env` and set `TRIPAY_MODE=production` or `DUITKU_MODE=production`. A sandbox key with production mode makes every payment fail.
3. `sudo blancectl env check`, `sudo blancectl deploy --same`.
4. Pay the smallest amount yourself, once with QRIS, once with a virtual account, once with an e-wallet.
5. **Money**, **Payments**: take back every credit from the sandbox.

Do not change the callback address later: Tripay stops the shop until it has checked it again.

### 6.4 A payment needs a decision

**Today** names it, with a link. What you may see:

| It says | Do |
|---|---|
| more or less money arrived than was asked | **What arrived** adds exactly that; or **The whole order** |
| the account is gone, or would have too much | **Nothing, close the order**, and pay back at the provider |
| **A payment came in for an order we do not know** (after a restore) | **Unknown payments**, **Find the customer**, **Give it to …**. It cannot count twice |
| the provider reports a refund | **Take back**; what the customer has spent already stays spent |
| **Payment providers are not asked any more** | the provider or its key has a problem: `sudo blancectl logs core`, then the provider's own page. No payment is lost, it is asked again |

### 6.5 Money back

As a rule there is credit and no cash back; the terms say so. When you decide otherwise: first **Take back** on the page of the payment, then send the money at the provider or by bank, and write its reference into the note. Never the
other way round, or the customer spends the credit meanwhile.

## 7. Crypto

Off by default, and it should stay off until a lawyer has said yes in writing.

> [!IMPORTANT]
> Bank Indonesia does not allow crypto as a means of payment in Indonesia. Visitors from Indonesia are therefore not offered it (`CRYPTO_BLOCK_COUNTRIES=ID`). Whether you may offer it to others, and how you
> tax it, is a question for your lawyer, not for this book. Tripay does not accept shops with crypto.

If the answer is yes: an account at OxaPay, a merchant key for this site only, coins USDT and USDC. *Never* put a payout key or the words of a wallet on the server. In `.env`: `CRYPTO_ENABLED=true`, `OXAPAY_MODE=sandbox`,
`OXAPAY_MERCHANT_KEY`; check, deploy, pay a test invoice, then `OXAPAY_MODE=production` and one real payment of the smallest amount. A customer has to accept a notice before each first payment.

The money stays at OxaPay until you move it by hand. Off again: `CRYPTO_ENABLED=false` and deploy. Payments that are open then are still added.

## 8. Mail and Telegram

### 8.1 Mail

Without mail nobody can sign up or get a new password.

1. At the mail provider add your domain. It shows some DNS records (SPF, DKIM, DMARC). Enter them at Cloudflare, "DNS", exactly, with the grey cloud. Wait until the provider says "verified".
2. In `.env`:

   ```
   MAIL_MODE=smtp
   MAIL_FROM='<Your name> <hello@<domain>>'
   SMTP_HOST=<from the provider>
   SMTP_PORT=465
   SMTP_USER=<from the provider>
   SMTP_PASSWORD='<from the provider>'
   OPS_EMAIL=<your own address>
   ```
3. `sudo blancectl env check`, `sudo blancectl deploy --same`, then **Settings**, **Send a test mail**.

If nothing arrives within a minute, look at **Mail** on the same page again: the answer of the mail server stands there. Oracle blocks port 25; 465 and 587 work.

### 8.2 The bot for customers

Customers link their account and get balance, notices, and a switch to pause a key.

1. In Telegram, write to @BotFather: `/newbot`, a name, a user name. Copy the token into `.env` as `TG_BOT_TOKEN`.
2. `sudo blancectl deploy --same`. `sudo blancectl logs bot` must say "at work".
3. On the website, as your own customer: **Account**, **Telegram**, and follow the page.

*Telegram's rules.* Digital goods may be sold inside Telegram only with Telegram's own "Stars", even when you also sell elsewhere. So the bot never names a price, a package or a way to pay. Do not ask us to add
that, and do not write it into the bot's description either.

`BOT_CHAT=on` lets customers talk to a model in Telegram with credit from the website; the documentation on the website then says so by itself. Whether Telegram allows this is not clear. Ask @BotSupport in writing first, and keep it `off` until they have answered. The bot has never yet
been used against the real Telegram: try each command once yourself before you tell customers.

### 8.3 Alarms for you

1. A second bot at @BotFather. Its token is `TG_OPS_BOT_TOKEN`. Two bots, because Telegram could block the one for customers, and the alarms must go on.
2. Write one message to it, open `https://api.telegram.org/bot<token>/getUpdates` in a browser, and copy the number behind `"chat":{"id":` into `TG_OPS_CHAT_ID`.
3. `sudo blancectl env check` and `sudo blancectl deploy --same`.

The machine looks at itself every minute and writes when something is wrong, again after four hours, and once more when it is over. The bot cannot tell you that the whole machine is gone. For that take the monitor from 2.11, and
`WATCH_HEARTBEAT_URL`: an address, for example from healthchecks.io, that the machine calls every minute. When the calls stop, the monitor writes to you.

## 9. New versions and changed settings

### 9.1 Deploy

```bash
sudo blancectl deploy sha256:<digest>         # the line that the workflow "image" printed (2.6)
```

What happens: signature, backup, start beside the old one, test questions, switch, five minutes of watching, old one off. Customers notice nothing; answers that run are finished. If the new version is bad it goes back by itself.

*When it goes back:*

- at least three calls ended in an error of ours, and clearly more often than with the version before;
- customers whom the version before still served are lost: turned away (503), left without an answer, or refused. It takes three of them and half of all who come back, or whoever made most of the requests and is turned away again and again;
- it crashes, or the sign-in page or the test question at the end fails.

Tries of one customer within a minute count as one call. Strangers count only when at least ten of them, and most of all who come, are turned away where the door was open before. Scanners, wrong keys, or somebody who has asked for a paused model all day count for nothing.

*When a 503 does not count:* while you have stopped **All model requests**, or when the version before cannot answer the test question either, because the maker is down. For that, `VERIFY_API_KEY` and `VERIFY_MODEL` must be filled in (2.10). The test question knows only the maker of that one model.

*What it cannot see:* an answer that breaks off in the middle, because nginx logs it like a whole one, a server that lets every request hang, and one or two customers who are refused, because an empty balance looks the same. The first two show in the test question.

*It went back, but the version is good,* because a maker went down in these minutes for example: nothing is lost. `sudo blancectl deploy sha256:<digest>` tries it again. `blancectl agent` does not do that by itself.

Keep the window open. If the connection breaks all the same, the machine ends the work in a good place within a minute or two: `sudo blancectl status` says which version is live, and when it is the old one, start again.

After a change in `.env`: `sudo blancectl deploy --same`. After a change of a `*_PIN` line: `sudo blancectl deploy --infra`, at a quiet hour, because it cuts long answers and gives about 10 seconds without service.

*Without typing anything:* `sudo systemctl enable --now blance-agent.service`. The machine then looks for a newly signed version itself. The other way is GitHub's runner, only for a private repository:
`sudo bash /opt/blance/host/install-runner.sh <owner>/<repository>` and the GitHub variable `DEPLOY_ON_VM=true`. Never give the runner's user the group `docker`.

### 9.2 Back to the version before

```bash
sudo blancectl rollback
sudo blancectl pins          # which versions are there
```

It takes about as long as a deploy and keeps all data. In the first quarter of an hour after a deploy it does not wait for long answers of the version before: they get 30 seconds, then they are cut. It refuses when the old version cannot read today's database. Then the way forward is a repaired version, not a restore.

### 9.3 Close the shop for some minutes

`sudo blancectl maintenance on`, later `sudo blancectl maintenance off`. Visitors read "Back in a moment", programs get 503. To stop only the sale of answers and leave the website open: console, **Stops**, **All model requests**.

### 9.4 Customers of the old gateway, once

They keep their user names, passwords, API keys and credit. Providers come too, switched off. Requests and payments of before stay behind.

Stop the old gateway first, or somebody spends credit there that you have already taken over. You need its database, the file `one-api.db` in its data folder, and the rupiah for one dollar
that it counted with. If you had its payment service, bring `billing.db` too: then you hear of payments that still wait.

*Always type this before you copy anything.* The last changes can lie in a file beside the database. Without these lines old balances are taken over, and nothing warns you:

```bash
sudo apt install sqlite3
sudo ls -l /opt/newapi/data/one-api.db /opt/newapi/billing-data/billing.db      # the second one only if you had its payment service
sudo sqlite3 /opt/newapi/data/one-api.db 'PRAGMA wal_checkpoint(TRUNCATE)'
sudo sqlite3 /opt/newapi/billing-data/billing.db 'PRAGMA wal_checkpoint(TRUNCATE)'
```

You should see: an answer that begins with `0` for each. With `1` the old gateway still runs: stop it and type the line again. When `ls` does not find a file, look for it first, and use the path that this prints:
`sudo find / -xdev '(' -name one-api.db -o -name billing.db ')'`. With a wrong path `sqlite3` makes an empty file and says `0` too.

```bash
sudo install -m 0600 -o blance -g blance /opt/newapi/data/one-api.db /opt/blance/data/old.db
sudo blancectl server import --from /data/old.db --rate 16300             # only shows the sums. 16300: your rupiah for one dollar
sudo blancectl server import --from /data/old.db --rate 16300 --commit    # takes everything over
```

You should see "same" behind customers, keys and credit, and a remark for everything that was not simply copied. For the payments: install `billing.db` in the same way as `/opt/blance/data/old-pay.db`,
and add `--billing /data/old-pay.db`. It works once; a second time is refused.

*Then destroy the old files.* They hold every key of your customers in clear text. If you must keep something, encrypt it first (`sudo apt install age`; the recipient is `BACKUP_AGE_RECIPIENT` in `.env`, and your paper opens it), and take the `.age` file off this machine:

```bash
sudo tar -C /opt/newapi -cz data billing-data | age -r <the recipient> > old-gateway.tar.gz.age     # only if you must keep it
sudo rm -f /opt/blance/data/old.db /opt/blance/data/old.db-wal /opt/blance/data/old.db-shm
sudo rm -f /opt/blance/data/old-pay.db /opt/blance/data/old-pay.db-wal /opt/blance/data/old-pay.db-shm
sudo rm -rf /opt/newapi/data /opt/newapi/billing-data /opt/newapi/backup
```

Delete the old gateway's backups in its second place too: they were only packed, not encrypted.

Then tell the customers: at the next sign-in they confirm their address and answer some questions, and before
that a maker with a list of countries does not serve them.

## 10. Backup and restore

### 10.1 What is saved, and where

Every night at 02:30: a copy of the database, checked, sealed with your backup key, kept 14 days on the machine. `.env` is *not* in it.

*The second place* saves you when the machine is gone. At Cloudflare R2: make a bucket for this only, set a lock of 30 days on it ("Bucket lock rules"), and make a token for this bucket only. Then:

```bash
sudo rclone config --config /opt/blance/rclone/rclone.conf     # new remote, name it second, type "s3", provider "Cloudflare"
sudoedit /opt/blance/.env                                     # BACKUP_RCLONE_REMOTE=second:<bucket>
sudo blancectl env check
sudo blancectl backup
```

The first command asks for the two keys of the token and the "endpoint"; Cloudflare shows all three when it has made the token. Press Enter at every other question, and `q` at the end.

You should see: "Done:" and the name of the copy. If the second place did not take it, that stands there in its place. `sudo blancectl restore` lists what lies in both places and changes nothing. Put a copy of `rclone.conf` into your password manager.

*Never more than seconds lost:* the continuous copy. It runs all the time, to a bucket of its own, and keeps every moment of the last 7 days. Without it, up to a day can be lost.
Make a second bucket for it and a token that may read and write only there. *No lock on this one:* old pieces are deleted all the time. This copy is not sealed by your key, so the bucket must be private.
Fill in the four lines `LITESTREAM_ACCESS_KEY_ID`, `LITESTREAM_SECRET_ACCESS_KEY`, `R2_ENDPOINT` and `R2_BUCKET`, then `sudo blancectl env check` and `sudo blancectl up`. The same after every change of these lines.

You should see: `sudo blancectl restore` names the continuous copy with a time of now. *Then copy `/opt/blance/.env` into your password manager again:* without these four lines a new machine does not find this copy.

*"The continuous copy waits":* the bucket holds the copy of another database, most often that of a lost machine, and it is not overwritten. Bring it back (10.3), or, if you do not want it, `sudo blancectl restart litestream --new-copy`. After any restore it goes on by itself.

### 10.2 Try it

A backup counts only when it was opened once. The machine checks every Sunday that the newest copy is whole, but it cannot open it, because the key is not there. So take the paper out once a month:

```bash
sudo blancectl drill --key-file /dev/stdin      # paste the backup key, Enter, then Ctrl-D
```

You should see that a copy was opened and that its sums agree. Nothing of the live service is touched.

### 10.3 A new machine

The aim is half an hour. In a rehearsal with a small database the commands from the fourth line on took about 2 minutes together. The rest is
waiting for Oracle and for Ubuntu's packages, and nobody has measured that on a real machine yet: do it once before you have customers (2.13), and write your own times here.

You need: the reserved address, `.env` and `rclone.conf` from the password manager, the paper with the backup key (not for the continuous copy), access to Oracle, Tailscale and GitHub, and the digest: the last run of the
workflow `image` shows it.

| Minutes | Step |
|---|---|
| 6 | Oracle: if the old machine is still in the list, terminate it. *It must never start again:* it would answer at your address and write its old state over the continuous copy. Then a new machine as in 2.3, and give it *the same reserved address*. If you have done 2.12: the rule for port 22 has to come back into the "Security Lists" first |
| 2 | Tailscale, "Machines": remove the dead server, or the new one gets another name |
| 1 | `git clone …` as in 2.7, with a new token. Then `sudo install -d /opt/blance && sudo install -m 0400 <your copy of .env> /opt/blance/.env` |
| 7 | `sudo RELEASE=sha256:<the digest> bash ~/kit/deploy/host/bootstrap.sh`. It finds your settings and asks for no keys, only whether it may add the firewall rules. It stops once for `sudo docker login ghcr.io`, as in 2.7 |
| 1 | Tailscale: points 3 and 4 of 2.5 again. The new machine has a new address there, and *with the old one in the rules you do not reach the console* |
| 1 | `sudo install -m 0600 <your copy of rclone.conf> /opt/blance/rclone/rclone.conf` |
| 2 | `sudo blancectl init`, then `sudo blancectl deploy sha256:<the digest>`. It starts empty, and with the four lines of 10.1 it says that the continuous copy waits: that is right. If you see now that a wrong master key was in `.env`: correct that line and go on, the restore brings the right one into force |
| 2 | *With the continuous copy:* `sudo blancectl restore continuous --operator <your name>`, and the word `restore` when it asks. It brings the last seconds before the loss, without a key |
| | *Without it, or when that fails:* `sudo blancectl restore` lists the copies, those of the second place too. `sudo blancectl restore <name> --operator <your name>`, then the key from the paper, and the word `restore` when it asks |
| 3 | After the restore: the list below. On another day close port 22 again (2.12) |

The tunnel needs nothing: the same token connects from the new machine.

### 10.4 After every restore

Everybody is signed out, every operator but you is switched off, and nothing is sold until you say so.

1. Sign in to the console.
2. `sudo blancectl server payments reconcile --since <day of the copy, such as 2026-12-23>`. It finds what was paid after the copy and adds it, each payment once. Duitku has no list: compare its own page with **Payments** by hand.
3. **Unknown payments**: payments of people who came after the copy.
4. **Stops**, lift the stop for all model requests. Customers are served again.
5. **Operators**: invite the others again.
6. `sudo blancectl verify`

What customers used between copy and loss is gone from the books; you carry it. New keys and new accounts from that time are gone too. With the continuous copy these are seconds, with a nightly one up to a day. Tell your customers on the website.

### 10.5 Back to an older copy on the same machine

Only when the data itself is damaged. A bad version needs `rollback`, not this.

- *With the continuous copy* you name a moment before the damage, at most 7 days ago, in the time of Jakarta: `sudo blancectl restore continuous --at 2026-12-23T14:05 --operator <your name>`. You get the state of that minute, at most half a minute older. Was it the wrong moment? Name another one, also a later one.
- *With a nightly copy:* `sudo blancectl restore` lists them. `sudo blancectl restore <file> --operator <your name>`, and type the key.

Then the word `restore`, and go on with 10.4. The database of before stays in `/opt/blance/data/before-…` until you delete it.

## 11. Changing secrets

When: a person who knew it has left, a computer was lost, or somebody might have seen it. Always in this order: make the new one, use it, then end the old one.

| Secret | How |
|---|---|
| *Tunnel token* (under 2 minutes, about 10 seconds without service) | Cloudflare, the tunnel, "Refresh token"; `sudoedit /opt/blance/.env`, `TUNNEL_TOKEN=`; `sudo blancectl env check`; `sudo blancectl restart cloudflared`. If the new one does not work, the old one goes on |
| *Key of a maker* | the maker, new key; console, the maker, **Add a key**; test it; **Remove** the old one; end it at the maker |
| *Master key* | 11.1 |
| *Backup key* | `sudo blancectl env new-backup-key`; new paper; `.env`; `sudo blancectl env confirm-backup-key`; `sudo blancectl backup`. Keep the old paper as long as old copies exist |
| *Tripay, Duitku, OxaPay* | new key on their page; `.env`; `sudo blancectl env check`; `sudo blancectl deploy --same`; one small payment. Payments in between are not lost |
| *Mail password* | the same; then **Send a test mail** |
| *Telegram tokens* | @BotFather, `/revoke`; `.env`; `sudo blancectl deploy --same` |
| *Password between bot and server* | `openssl rand -hex 32` into `BOT_SERVICE_TOKEN`; `sudo blancectl deploy --same` |
| *Your password* | console, your name, **Change the password** |
| *Second factor of an operator* | another owner: **Operators**, **Reset second factor**. The only owner: `sudo blancectl server operator reset-2fa <name>` |
| *Release key* | new pair (2.6); `RELEASE_PUBLIC_KEY` in `.env` first with the last signed version still running; then the secret at GitHub; then build a new version |
| *Bucket tokens* | new token; `rclone.conf` or `.env`; `sudo blancectl backup`; delete the old one |
| *Token for the image* (2.6), also when its time is over | new one at GitHub; `sudo docker login ghcr.io`; delete the old one |
| *Tailscale, a lost device* | "Machines", remove the device, at once |

### 11.1 The master key

1. `openssl rand -base64 32` gives the new key. In `.env` it stands first, with a higher number: `CORE_MASTER_KEYS='2:<new>,1:<old>'`
2. `sudo blancectl deploy --same`
3. `sudo blancectl server keys rewrap`, then `sudo blancectl server keys status`: nothing waits any more.
4. Write the new key on paper, `sudo blancectl env confirm-master-key`.
5. Take the old one out of `.env` and deploy again. *Keep the old paper for as long as copies of that time exist*: they open only with it.

If the machine itself was broken into, the keys inside must change too: `sudo blancectl server keys rotate customer`, the same with `provider`, `lookup` and `audit`. And every maker's key.

## 12. Something is wrong

Always first:

```bash
sudo blancectl status
sudo blancectl verify
```

`verify` names the fault and, after "do:", what to do. Then **Today** in the console.

| What people see | What it is | Do |
|---|---|---|
| Cloudflare page "Error 1033" | the tunnel is not connected | `sudo blancectl logs cloudflared`. "Unauthorized": the token is wrong (section 11). Else `sudo blancectl restart cloudflared` |
| "Back in a moment", 503 | maintenance is on, or no server answers | `sudo blancectl status` says which. `sudo blancectl maintenance off`, or `sudo blancectl up` |
| every model answers 503 `service_paused` | a stop is set | **Stops** |
| one model answers 503 `model_unavailable` | its maker | 12.2 |
| 403 `country_not_supported` for everybody | Cloudflare sends no country | 2.4, "IP Geolocation" |
| 401 `invalid_api_key` | the customer's key: wrong or deleted | their page, **Keys** |
| 402 | their cap or their balance is used up | nothing; the message says which of the two |
| 429 `rate_limited` | too fast for one account | wait. For a good customer: on the page of the customer, **What you can do**, **Change limits** |
| the console does not open | your device is not in the tailnet | start Tailscale; `tailscale status`; then `sudo blancectl ops-url` |
| nobody can sign up | mail is off, or the facts of 2.9 are missing | **Today** says which |

### 12.1 The disk is full

From 80 % you get an alarm; at 95 % the database can stop taking requests.

```bash
df -h /
sudo du -xh --max-depth=2 /opt/blance /var/lib/docker | sort -h | tail
sudo docker image prune --all            # old versions; the way back loads its version again
sudo journalctl --vacuum-size=200M
sudo ls /opt/blance/data                 # folders "before-…" of old restores can be deleted
```

Still too small: `BACKUP_KEEP_DAYS=7` in `.env`, or a larger boot volume at Oracle (up to 200 GB is free). *Never delete a file `blance.db`, `blance.db-wal` or `blance.db-shm`*: that is the money. When there is room again the server goes on by
itself. Then `sudo blancectl verify`.

### 12.2 A maker is down

**Today** says that a maker fails, or that it is off after errors. The page of the maker shows the last problem.

| It says | Do |
|---|---|
| its key was refused | **Add a key**, test it, switch the maker on again |
| **Our account there cannot pay or is on hold** | pay at the maker, or write to it. The server tries again by itself |
| **It cannot be reached now** | look at the maker's status page and wait. It is tried again by itself |

Customers get an error and pay nothing for it. If another maker has the same model, give it a second way: the model, **Add a provider**, with a higher number for priority. For a longer outage write a note on your status page.

### 12.3 The server does not start or answers badly

`sudo blancectl logs core` shows its own words. After a new version: `sudo blancectl rollback`. After a change in `.env`: `sudo blancectl env check`; the running server keeps the old values until a deploy has worked. After a restart of the machine: `sudo blancectl up`.

Website dead, server healthy, and `verify --local` full of 503: the firewall rules of the machine were loaded again without Docker's. Check 26 of `verify` shows it. `sudo systemctl restart docker` puts them back; answers go on.

### 12.4 The sums do not agree

**The nightly check of the ledger failed**, or `sudo blancectl server doctor` finds something. This must never happen. Stop all model requests, make a backup, and give the output of `doctor` to the programmer. Do not correct balances by hand before the cause is known.

### 12.5 A key was stolen

*A customer's key.* They delete it and make a new one. What was used until then is used; the cap of the key is the most they can lose.

*A maker's key.* End it *at the maker* first, then **Add a key** here. Compare the maker's list of usage with **Margin**.

*The machine, or your operator account.*

1. **Stops**, **All model requests**. If you cannot get in: `sudo blancectl maintenance on`.
2. **Operators**: switch everybody off whom you do not know. **What operators did** shows every step; `sudo blancectl server audit verify` says whether somebody changed that log.
3. If the machine was entered: stop it in Oracle's console, end the token of the continuous copy at Cloudflare, and put a new one into your copy of `.env`. Then a new machine (10.3) with a new version, and *every* secret of section 11. If the damage is in the data too, take a moment before it (10.5).
4. Personal data may have been seen: the clock of 13.2 runs.

### 12.6 The tunnel or Cloudflare is down

Look at cloudflarestatus.com. There is no second way in for customers, on purpose. Wait, and write on your status page. The console works through Tailscale all the time.

### 12.7 A paper is lost

Master key: the running machine still has it. `sudo grep CORE_MASTER_KEYS /opt/blance/.env`, write it down again, `sudo blancectl env confirm-master-key`. If somebody may have found the paper, make a new one (11.1).
Backup key: it is nowhere else. Make a new one today and a backup right after (section 11); the older copies cannot be opened any more. Release key: section 11.

### 12.8 Oracle takes the machine back

Oracle may reclaim a machine of the free allowance that has little to do for 7 days (processor, network and memory all below 20 %). A small shop looks like that. An account with "Pay As You Go" is the usual protection (2.3), and Oracle writes a mail before; read
mails from Oracle.

If it is stopped: start it in Oracle's console. Everything comes back by itself; `sudo blancectl verify`. If it is gone: 10.3. Customers see "Error 1033" meanwhile; their keys work again afterwards without any change.

## 13. Personal data

### 13.1 Somebody asks about their data

The law (UU PDP) gives you *72 hours* from the moment the request arrives, also on a weekend.

1. Make sure that it is really them: they asked on the website while signed in, or the mail comes from the address of the account.
2. Asked on the website, under Account, the request stands in the console by itself. Asked by mail or phone: on the page of the customer, **What you can do**, **Write down a privacy request**. **Today** and **Log**, **Privacy requests** show how much time is left.
3. Do it:

| They want | Do |
|---|---|
| a copy | **Download their data**. Send it only to the address of the account. Delete your own copy. They can also do it themselves on the website, under Account |
| to be deleted | **Close the account**. It ends at once and is erased after 7 days; until then they can change their mind. Payments and the ledger stay for 10 years without the name, because tax law asks for it |
| a correction | **Change facts and remark**. Address and password they change themselves |
| a stop, or an objection | **Put on hold**, or explain |

4. **Privacy requests**, **Answer …**: say what you have done. It goes out by mail.

### 13.2 Data got out: 72 hours

When somebody may have seen personal data who should not have:

- *At once*: stop the leak (12.5). Write down the time at which you learned of it. Change nothing that could be proof: `sudo blancectl backup`, and copy `/opt/blance/logs`.
- *Within a day*: whose data, which data, how many people. Call the lawyer.
- *Within 72 hours*: write to each person concerned and to the authority: which data, when and how it happened, what you have done and what they should do. If it concerns the public, publish it too.
- Then the incident form.

The nightly copies still hold people who were erased, for at most 30 days. After a restore: erase again who was erased since that copy. The journal closes their account and their keys again, but look at each one.

## 14. Incident form

```markdown
# <day>: <one line: what happened>

- Noticed: <time WIB> by <alarm, customer, by chance>
- Over: <time WIB>
- Who could not do what:
- Money: <wrong charges, payments without credit, our loss>
- Personal data: <none, or whose and which; then 13.2 with its deadline>

## What happened when
- HH:MM

## Proof
- output of `sudo blancectl verify` and `status`
- numbers of requests (`req_…`) and payments (`TU-…`), never names or keys

## Why it could happen

## What was repaired

## What will be different
- [ ] <what> (<who>, until <when>)
- [ ] customers told, or not needed because
- [ ] credit given back, or not needed because
```

## 15. Programs for customers

`blance` for the command line and the desktop app are built at GitHub, for Linux, macOS and Windows.

1. Once: a second key pair with `minisign -G -W -s client.key -p client.pub`. `client.pub` replaces `deploy/dist/client.pub` in the repository; `client.key` becomes the secret `CLIENT_KEY` in an environment `client-release` that allows only tags `client-v*`. Keep
   `client.key` offline too: with it somebody could give your customers a false program.
2. Once: the GitHub variable `SITE_URL=https://<domain>`, and a public bucket for the files (the names are at the top of `.github/workflows/clients.yml`). In `/opt/blance/.env`: `DOWNLOADS_URL`.
   The desktop app is built only with the variable `DESKTOP=true`. Certificates of Apple and Windows, if you have them, belong into an environment `client-sign` that also allows only tags
   `client-v*`, never into the secrets of the whole repository.
3. Each time: raise the version in `Cargo.toml`, with `DESKTOP=true` also the one in `crates/desktop/Cargo.toml` to the same number. The version also stands in both lock files, so write
   `cargo update --workspace` and `cargo update --workspace --manifest-path crates/desktop/Cargo.toml`, or every check refuses the change. Merge, then `git tag client-v<version>` and `git push origin client-v<version>`.
4. The desktop app alone: raise the version in `crates/desktop/Cargo.toml`, write the second of these commands, merge, then `git tag desktop-v<version>` and `git push origin desktop-v<version>`. `.github/workflows/desktop.yml` builds it and puts the files
   with `SHA256SUMS` into a GitHub release. The environment `client-sign` has to allow the tags `desktop-v*` too. The start program of the
   AppImage comes from another project and is taken only with the checksum in `deploy/dist/desktop/appimage-runtime.sums`; the file says how to change it.

| | Cost | Without it |
|---|---|---|
| Apple Developer Program | USD 99 a year | macOS stops the first start of the desktop app until the customer allows it |
| certificate for Windows | a few hundred USD a year | Windows warns before the first start |

Until the first release the page for downloads says that there is none yet.

## 16. The checks of verify

`sudo blancectl verify` asks everything, `--local` only what needs no internet, `--owner` only your own list. The end is 0 when all is good, 1 for a fault, 2 when only your own list is open.

| | Good means |
|---|---|
| 01 | the server is ready and can write to its database |
| 02, 12, 17 | API, website and console answer behind nginx, and nothing answers at the wrong door |
| 03, 04, 05, 13 | the same from the internet: list of models, a streamed answer in both formats, 401 without a key, the website |
| 06 | the console is reachable in the tailnet only, *funnel is off* |
| 07, 11 | all containers run, each from a fixed version |
| 08, 21 | a backup younger than a day; one was opened in the last days |
| 09 | no port is open to the internet |
| 10 | the machine goes out with its reserved address |
| 14, 15 | payments are asked for; a forged message is refused |
| 16 | nobody can make a key without a cap |
| 19 | one server does the regular work, all sums agree |
| 20 | mails go out |
| 22 | disk, updates, timers |
| 23 | no runner, or the repository is private |
| 24 | nobody has cut or changed the log of what operators did |
| 25 | of the requests of the last 5 minutes hardly any ended in an error of ours, and few were turned away or left without an answer |
| 26 | our firewall rules and those of Docker are in place |
| 27 | only root can read the files with secrets |
| 30, 31 | you have proved both papers |
| 32 | a maker has a recorded approval |
| 33 | your facts for the terms and the rate of the dollar are filled in |
