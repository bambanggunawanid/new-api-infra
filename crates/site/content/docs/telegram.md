+++
title = "Telegram bot"
summary = "Connect Telegram to your account to see your balance and usage, get notices, and pause a key from your phone."
group = "Apps and account API"
order = 17
updated = 2026-12-23
+++

## What the bot can do

The bot shows your balance, your usage and your keys, sends you notices, and can pause a key. It never shows a key, never creates one and never takes payments.

{% if bot_chat %}It also answers questions with a model that you choose. See [Ask a model](#ask-a-model).{% else %}The bot does not answer questions with a model.{% endif %}

Every function of the bot is also on the website.

> **Note.** Chats with bots are not end-to-end encrypted in Telegram. Do not send keys or passwords to the bot.

## Connect your account

You confirm twice, once in Telegram and once on the website. So nobody can connect their Telegram to your account with a copied link.

1. On the website, open [Account, Telegram](/app/account/telegram). If the bot is not offered at the moment, the page says so.
2. Choose how much chats may spend, then select **Make a link for Telegram**. The page shows a link and a picture to scan with your phone. The link is valid for 10 minutes and works once.
3. The bot shows your e-mail address, partly hidden. Select Connect if it is yours.
4. Go back to the website and select **I pressed Connect**. It shows the name of the Telegram account that wants to connect. Select **Allow** if it is yours, or **Refuse, this is not me**.

Nothing works before the last step. Afterwards you get an e-mail that says Telegram was connected.

You can connect up to three Telegram accounts. One Telegram account can be connected to one account here.

> **Note.** Select Connect in Telegram only if you just started this on the website yourself.

The bot's key is made when you select Allow. You see it under [Keys](/app/keys), and you can pause it or change its cap like any other key.

## Commands

| Command | What it does |
|---|---|
| `/start` | Explains the bot, or connects your account when you come from the website. |
| `/balance` | Shows your balance, what is held for running requests, and a picture of your floor of tiles. |
| `/usage` | Shows usage of today, of 7 days and of this month. |
{% if bot_chat %}| `/model` | Chooses the model that answers you. |
| `/new` | Begins a new conversation. |
{% endif %}| `/keys` | Shows your keys with their state and what they spent. Each key has a button to pause it. |
| `/settings` | Switches notices on or off, and changes the language. |
| `/unlink` | Ends the connection. |
| `/privacy` | Shows how the bot handles your data. |
| `/help` | Lists the commands. |
| `/paysupport` | Says where to write about a payment. |

The bot writes in English or Indonesian. It starts with the language of your Telegram.

It works in private chats only. It leaves groups.

{% if bot_chat %}## Ask a model

Send a message, and the model answers. It is paid from your balance with the bot's own key, up to the cap that you gave it.

- Choose the model with `/model`. `/new` forgets what was said and begins again.
- You can add one file to a message: a picture up to 5 MB, a PDF up to 10 MB, or a text file up to 1 MB.
- An answer has at most 4.096 tokens. You can ask up to 300 questions a day.
- The conversation is kept only in the memory of the bot, for at most 24 hours. We do not store it. Telegram keeps the messages in your chat.

{% endif %}## Pause a key

Send `/keys` and select Pause next to the key. New requests with this key are refused from then on. Requests that are already running go on and are charged.

For 10 minutes you can undo the pause in Telegram. After that, resume the key on its page under [Keys](/app/keys). The bot cannot resume a key that was paused somewhere else, and it cannot raise a cap.

## Notices

| Notice | When | Can be switched off |
|---|---|---|
| Low balance | The balance falls below the level for this notice. | Yes |
| Key near its cap | The key has spent 80% of its cap. | Yes |
| Key at its cap | A request was refused because of the cap. | Yes |
| Payment credited | The credit of a payment is on your balance. | Yes |
| New sign-in | Somebody signed in to your account. | No |
| New device | A command line or desktop app was connected to your account. | No |

A key sends the notices about its cap once per period. After you change the cap they can come again.

Between 22:00 and 07:00 in the time zone of your account, notices come without sound.

Choose your notices with `/settings`, or on the website under [Account, Notices](/app/account/notices). There you also set the level for low balance, and which notices come by e-mail.

If you see a sign-in that was not you, change your password and end the session under [Sessions](/app/account/sessions).

## Disconnect

Send `/unlink`, or remove the connection on the website. The bot's key stops at once, and you get no more notices in Telegram.

If you block the bot in Telegram, it stops sending.
