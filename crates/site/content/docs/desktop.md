+++
title = "Desktop app"
summary = "A native app to chat with models and to watch your balance, keys and requests, with its own key and its own cap."
group = "Apps and account API"
order = 16
updated = 2026-12-23
+++

## Install

Download the app from the page [Apps](/apps). It lists the files for each system that the app is offered for today, with checksums, and says what your system shows when a file is not signed.

| System | Needs |
|---|---|
| macOS | macOS 12 or newer |
| Windows | Graphics with Direct3D 11 |
| Linux | Graphics with Vulkan or OpenGL |

On a computer without such graphics, use the [command line](/docs/command-line).

For Linux there are a package for Debian and Ubuntu (22.04 or newer), an AppImage for other systems, and an archive with the program alone. The AppImage starts without installing: make the file executable, then open it.

### If your system warns you

Signing a program for macOS and Windows needs certificates from Apple and from a certificate authority. The page Apps marks every file that has none. The app is the same, but the system cannot tell who made it, so it stops you once.

- **macOS** says that the app cannot be opened because Apple cannot check it. Close the message, open System Settings, Privacy & Security, scroll down and select **Open Anyway**. macOS asks for your password and remembers the answer.
- **Windows** shows "Windows protected your PC". Select **More info**, then **Run anyway**.
- **Linux** does not check who made a program.

Before you allow it, compare the checksum of the file with the one on the page:

```bash Linux
sha256sum blance-desktop-*.deb
```
```bash macOS
shasum -a 256 blance-desktop-*.dmg
```
```powershell Windows
Get-FileHash blance-desktop-*-setup.exe
```

If the checksum is different, delete the file and tell us.

## Sign in

Select **Sign in with your browser**. Your browser opens and shows the name of the program, the name of your computer and what the app may do. Choose how much the app may spend and for which period, then select Allow.

**Sign in on another device** is for a computer without a usable browser. The app shows a code, and you type it on a phone or another computer. It works like the [sign-in of the command line](/docs/command-line#on-a-computer-without-a-browser). The right to change keys is a separate box there, and it is not ticked.

The app gets its own key with this cap. You see the key under [Keys](/app/keys), and you can pause it there or change its cap. The app cannot pay, and it cannot change your password or your e-mail address. **Add credit** opens the website.

Access ends after 90 days without use, and after one year in any case. To end it at once, sign out in the app or remove the device under [Devices](/app/account/devices).

> **Note.** Both stop the key of the app and the keys that were made with its sign-in.

## Chat

Before you send a message, the app shows the most it can cost. Under each answer it shows the real cost, the tokens and the time.

- **Model.** You can change the model in the middle of a conversation.
- **Stop, retry, edit.** You can stop an answer, ask for it again, or edit your last question and send it again. Every new try is a new request with its own cost.
- **Files.** Attach images (PNG, JPEG, WebP, GIF), PDF files, and text and code files. Drop them on the window, paste them or choose them.
- **Search.** The app searches all your conversations. You can rename, pin, archive and delete them.
- **Export.** Save one conversation as Markdown or JSON, or all of them as a ZIP file.
- **Presets.** Save a model, instructions, a longest answer and files under a name.

> **Money.** You pay for the tokens of each request, like in your own code. If you stop an answer, you pay for the input and for what was written until then.

The app does not load pictures from the web that an answer points to. It shows the address, and you can open it yourself.

### Shortcuts

`Mod` is Cmd on macOS and Ctrl on Windows and Linux.

| Keys | What they do |
|---|---|
| Enter | Sends the message. |
| Shift+Enter | Starts a new line. |
| Esc | Stops the answer. |
| Mod+N | Starts a new conversation. |
| Mod+K | Searches conversations and commands. |
| Mod+F | Finds text in this conversation. |
| Mod+Shift+M | Changes the model. |
| Mod+Shift+A | Attaches a file. |
| Up, in an empty field | Edits the last question. |
| Mod+Shift+C | Copies the last answer. |
| Mod+Shift+K | Copies the last code block. |
| Mod+/ | Shows all shortcuts. |

In the settings you can also switch on a shortcut that opens a small window for one question from any program. It is off at first.

### Where conversations are

Conversations stay on your computer, one file per conversation. We do not store them. The [command line](/docs/command-line#where-conversations-are) uses the same folder, so you can continue a chat in the other program. What one program writes appears in the other after a few seconds. While one writes an answer, the other cannot write in the same conversation.

Under Settings you can choose another folder. The app moves everything there, also for the command line.

## Balance, keys and requests

Your balance and the cap of the app's key are always in view. **Home** shows the same floor of tiles as the page Home on the website, the keys near their cap and your last requests. **Keys** has one row for each key with its state, what it spent and its cap. Each key has the same pattern and colour everywhere.

You can pause every key and lower its cap. Creating a key, raising a cap and resuming a key work only for keys made with this sign-in, and only up to the amount you allowed. When you want more than that, the app opens the page of the key on the website, and you confirm there. Rename and delete keys on the website, under [Keys](/app/keys). The rule is explained under [Allowance](/docs/account-api#allowance).

The app can show a notice when your balance is low, when a key has reached its cap, and when a long answer is finished.

## Without a connection

You can read and search your conversations. A message you write stays in its field with a Send button. The app never sends it by itself when the connection is back, because it costs money.

If the connection breaks during an answer, the part you have is saved. The app then asks the server what the request cost and shows it. You also find it under [Requests](/app/requests).

## What the app stores and sends

- Your sign-in is stored in the keychain of your system. Where there is none, it is stored in a file that only you can read, and the app tells you.
- A sign-in belongs to one server address and is never sent to another one.
- The app sends no usage statistics.

## Update

The app tells you when there is a new version and opens the page where you download it. It does not install by itself. If your version is too old to work with the service, you can still read your conversations, but not send messages.
