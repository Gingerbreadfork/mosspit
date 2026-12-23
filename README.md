<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/hero-dark.svg">
  <img alt="Mosspit, and six of its bots, each a small moss ball with a face: one waiting on you, one thinking, one running a tool, one stuck, one done and one resting." src="docs/readme/hero-light.svg">
</picture>

A desktop app for keeping several AI bots and talking to each of them, on your own Hermes Agent server, any server that speaks the OpenAI chat API, your ChatGPT subscription, the Claude Code you installed and signed in to, or the command-line agent of another AI subscription, such as GitHub Copilot, Cursor or opencode.

Each bot is a small moss ball, and its face shows what it is doing. A bot waiting on you wears a ring. One that is thinking bobs under a few bubbles, one running a tool gets on with it, one that is stuck frowns, one that is done smiles, and one at rest sleeps. A glance at the list tells you which bot needs you.

The faces move while you are using Mosspit and settle when you are not. **Settings** has a **Faces** choice if you would rather they always move, or move in small steps, which asks less of the processor.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/main-window-dark.webp">
  <img alt="The main window. Reed, a bot that fixes flaky tests, is waiting for permission to push a branch. The list on the left shows the other bots working, stuck and resting." src="docs/screenshots/main-window-light.webp">
</picture>

## What it does

### It asks before it acts

You watch a Hermes agent's tool calls as they happen. When it wants to run a command that needs your say, the bot waits on you and shows the exact command. Allow it once, always allow it, or deny it, with the buttons or with Y, Shift+Y and N. When Hermes marks a command as risky, the card says so.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/asks-dark.svg">
  <img alt="A request card from Reed: Reed wants to push fix/reconnect to origin, with the command git push -u origin fix/reconnect and the buttons Allow once, Always allow and Deny. Allow once is pressed, the push runs and finishes with a tick, and Reed goes from waiting on you to running a tool to done." src="docs/readme/asks-light.svg">
</picture>

### It works while you are away

Mosspit can send a bot a message on a schedule: every day, on weekdays, every few hours, or once. Each run starts its own conversation, and the schedule says when it last ran and when it runs next.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/away-dark.svg">
  <img alt="A schedule called Morning build check that messages Reed on weekdays at 9:00 AM. Through a week Reed runs each weekday morning and is done, the weekend has no run, and the line reads: Ran today at 9:00 AM. Next run on Monday at 9:00 AM." src="docs/readme/away-light.svg">
</picture>

### You can talk to it while it works

Send a message while a bot is working. A bot on Hermes, on your ChatGPT subscription or on Claude Code reads it after its current step. A bot on an OpenAI-compatible server or a command-line agent gets it once its reply is done.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/talk-dark.svg">
  <img alt="While Reed runs the tests, a message to leave the retry timings alone is held under the conversation with the words: Reed reads this after its current step. The tests pass, Reed takes the message up and replies." src="docs/readme/talk-light.svg">
</picture>

It also lets you:

- Give each bot a role and instructions, try them out before you save, or let a short interview draft them.
- Attach images and text files by picking, pasting or dragging them in.
- Read the conversations a Hermes server holds from its other apps, such as Telegram or Slack, and continue any of them in Mosspit.
- Get a desktop notification when a bot finishes, gets stuck or needs you.

## Status

Version 0.1.6. It runs on Linux only, on x86_64. Android comes next, then Windows and macOS.

## Install

Each [release](https://github.com/Gingerbreadfork/mosspit/releases) carries three packages. Download the one for your system and install it.

Debian, Ubuntu and their relatives:

```sh
sudo apt install ./Mosspit_0.1.6_amd64.deb
```

Fedora and its relatives:

```sh
sudo dnf install ./Mosspit-0.1.6-1.x86_64.rpm
```

Any other distribution, as an AppImage:

```sh
chmod +x Mosspit_0.1.6_amd64.AppImage
./Mosspit_0.1.6_amd64.AppImage
```

Mosspit needs WebKitGTK 4.1 and GTK 3. The deb and rpm install them for you, and the AppImage carries its own. It keeps API keys in your desktop's key store, so it needs one that speaks the Secret Service API, such as GNOME Keyring. Notifications use your desktop's notification service.

All three packages update themselves. Mosspit looks for a new release on GitHub when it starts and every six hours. It sends nothing about you or your bots, though GitHub sees your IP address as it would for any download. A new version is offered at the foot of the bot list and in Settings, and a package whose signature does not match is refused. You can turn the check off in Settings.

## First steps

### Connect a backend

In an empty window, choose what you have: a model server, Hermes Agent or a subscription. Later, open **Backends** at the foot of the bot list and press **Add a backend**. Choose the kind, give it a name, and fill in its address and API key. **Test** checks the connection before you save.

**Hermes Agent.** Hermes's API server is off until you switch it on. On the machine that runs Hermes, set:

```sh
API_SERVER_ENABLED=true
API_SERVER_KEY=a-key-of-at-least-16-characters
# Only to reach it from another device, this machine's address:
API_SERVER_HOST=192.168.1.20
```

Then start Hermes again. In Mosspit the address is that machine and the API server's port, such as `http://192.168.1.20:8642`, and the API key is the `API_SERVER_KEY` you set.

**Any server that speaks the OpenAI chat API.** The address ends in `/v1`, such as `http://host:port/v1`. Add an API key if the server asks for one. You choose the model when you make a bot, from the list the server gives.

**Your ChatGPT subscription.** Mosspit reaches it through OpenAI's Codex command-line tool, so install Codex first. Choose **ChatGPT subscription** as the kind. Mosspit looks for Codex where it is usually installed, and runs the newest copy if it finds more than one. If you keep it somewhere else, say where under **Where Codex is**. Press **Sign in with ChatGPT** to sign in in your browser, and the form moves on by itself once you have. Mosspit never sees your password. The backend's row shows your plan and how much of each usage limit is used. One ChatGPT backend is all Mosspit needs. A sandboxed Flatpak copy of Mosspit can't start Codex, so it doesn't offer this kind.

A bot on your ChatGPT subscription runs commands and changes files on this computer, inside Codex's own sandbox. It works in a folder: its own empty one, which Mosspit makes, or one you choose. In that folder it may either read, asking before it runs or changes anything, or read and change files, asking before anything beyond that. Every request shows the exact command and the folder it would run in, and you allow it once, allow it for the rest of that conversation's session, or deny it.

**Claude Code.** Install Claude Code and sign in to it in a terminal first, as its maker describes, then choose **Claude Code** as the kind. Mosspit looks for it where it is usually installed, and runs the newest copy if it finds more than one. If you keep it somewhere else, say where under **Where Claude Code is**. The form shows the version it found and your plan, such as "Found Claude Code 2.1.332. Signed in, Claude Max." If Claude Code isn't signed in, run `claude` in a terminal and sign in there, then press **Check again**. Mosspit never signs you in and never sees your password or tokens. The backend's row shows your plan and how much of each usage limit is used, once Claude Code has said. If you pay per token rather than through a plan, the row says so, and each turn's cost is the price Claude Code reports. One Claude Code backend is all Mosspit needs. A sandboxed Flatpak copy of Mosspit can't start Claude Code, so it doesn't offer this kind.

A bot on Claude Code runs commands and changes files on this computer, in its own empty folder or one you choose. In that folder it may either read, asking before it runs or changes anything, or read and change files, asking before anything beyond that. Your own Claude Code settings still apply, so anything they already allow runs without asking. Every request shows the exact command or file, and you allow it once, allow it for the rest of that conversation's session when Claude Code offers that, or deny it. A question the bot asks you is answered in Mosspit.

**Another subscription, through its own command-line agent.** GitHub Copilot, Cursor, Grok, Mistral Vibe, Google Antigravity, opencode, Qwen Code and Kiro each have a command-line agent that you sign in to with your own account, and Mosspit can run it for you. Install the agent and sign in to it in a terminal first, as its maker describes. Then choose it by name as the kind. Mosspit looks for it where it is usually installed, and if you keep it somewhere else, say where. The form shows the agent's name and version once it finds it, or the command to run in a terminal if the agent says it isn't signed in. Mosspit never signs in for you and never sees your password or tokens: the agent keeps its own sign-in. One backend for each of these is all Mosspit needs.

For an agent Mosspit doesn't know by name, choose **Another agent**, give it a name, and write the command that starts it as an Agent Client Protocol server, such as `/usr/local/bin/some-agent acp`. The command is never given to a shell.

Before Mosspit first runs a program you typed, whether here, for another agent, or under **Where Codex is** or **Where Claude Code is**, it asks in a window of its own that shows the exact program and each argument. Only **Allow** lets the backend be saved.

A bot on one of these agents runs commands and changes files on this computer, in its own empty folder or one you choose. The agent decides for itself when to ask first, from its own settings, and Mosspit shows you every request it makes, with the exact command or files and the buttons the agent offers. Google's terms allow its agent to run only for a person at the keyboard, so a bot on Google Antigravity can't be given a schedule. A sandboxed Flatpak copy of Mosspit can't start these agents, so it doesn't offer them.

An address that starts with `http://` and is not on your own computer is noted as not encrypted under **Backends**, because anyone on that network can read what is sent.

To change a backend, press **Edit** beside it under **Backends**. Any backend can be renamed. A Hermes server or a model server can also take a new address or a new API key, once none of its bots is at work. That is for the same server at a new address: to use a different server, add it as a backend and move the bots to it.

### Make a bot and say hello

Press **New** or Ctrl+N. Give the bot a name and a role, choose its backend, and choose a model or, on Hermes, which of the server's bots it runs as. On your ChatGPT subscription or Claude Code you also choose its thinking effort, its folder and what it may do there. On a command-line agent you choose its folder and whichever options the agent offers, such as its model, thinking effort and mode. On a server that speaks the OpenAI chat API you may choose its thinking effort, which starts on the server's own default. Not every server or model takes one, and if the server refuses it, the conversation says so and you set it back to the default. Instructions are optional: write your own, start from an example, or press **Draft with an interview**. **Try it** on the right is a scratch conversation that uses what you have written, and nothing in it is saved.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/bot-editor-dark.webp">
  <img alt="Editing Reed: its name, role, Hermes bot and instructions on the left, and a pane to try them on the right with questions to start from." src="docs/screenshots/bot-editor-light.webp">
</picture>

Press **Create**, type in the message box at the bottom and press Enter.

You can change a bot's backend and model whenever it isn't working on something. Choose them in **Edit**, or press the model beside **Attach** in the message box for a quick change of just those two. The bot carries on in the same conversation, and a line in it says where the bot now runs. The new backend hasn't seen what was said, so your next message takes the conversation so far along with it. A long conversation takes its most recent part, attachments go by their names, and tool calls are named in a few words. A bot's older conversations move the same way when you next write in them.

Beside the model, a small brain and a word say how hard the bot thinks, such as High. Press it to choose another of the levels its model or agent offers. The change applies from your next message, even while the bot is working, and leaves the reply it is on alone. A bot on Hermes, or on a model or agent with no levels to choose, shows none.

### Keep bots in groups

Once you have more than a handful of bots, put them in groups, one for each project or part of your day. Press **New group** under the bots and give it a name, or right-click a bot and choose where it goes. You can also drag a bot onto a group, and choose a bot's group in **Edit**.

Each group is a section of the list that you can fold. A folded group still says how many of its bots are working, stuck or done. Bots waiting on you stay at the top of the list whatever their group, with a schedule's run or a Hermes conversation that waits beside them, so a request is never out of sight. Each shows the command or the question it is waiting on. Drag a group's heading to move it, and point at the heading to rename it, delete it or start a new bot in it. Deleting a group keeps its bots. **Find** also searches by a group's name.

### Have bots work together

Tag another bot in a message and the bot you are writing to may pass its work on to it. Type `@` in the message box and choose a bot from the list, or keep typing its name: "Write a poem about goats and have @Fern edit it after."

When the first bot's reply starts a line with `@Fern`, Mosspit puts the whole reply into Fern's own conversation as a message from that bot, and Fern starts on it. If Fern is busy, the message waits there until Fern has finished, and you can remove it while it waits. Fern can send its work back the same way, and otherwise its reply stays in its conversation for you to read. Each conversation shows what was passed and to whom, and the names open the other bot's conversation.

A bot can pass work only to the bots you tagged, and back to the bot that sent it. For one request each bot passes to another only once, so two bots never keep answering each other. Send another message to go round again.

### Look at what Hermes already has

A Hermes backend gets its own section in the list on the left. It holds the server's own conversations, from wherever they started. Open one to read it, and press **Continue in Mosspit** to carry on with a copy here. The original stays where it is.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/hermes-conversations-dark.webp">
  <img alt="A Hermes server's conversation from Slack, opened in Mosspit, with the tools the server's agent can use listed on the right." src="docs/screenshots/hermes-conversations-light.webp">
</picture>

### Set up a schedule

In **Schedules**, press **New**, choose a bot and write the message it should be sent. Each run starts its own conversation, and the inspector lists every run. Schedules run while Mosspit is running, so turn on **Keep Mosspit running when its window is closed** and **Start Mosspit when I log in** in Settings if you want them to run unattended.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/schedules-dark.webp">
  <img alt="A schedule that asks Reed about last night's build every weekday at 9:00 AM, with its past runs on the right." src="docs/screenshots/schedules-light.webp">
</picture>

## What stays on your computer

- Conversations, attachments, bots, schedules and settings are kept in a SQLite database at `~/.local/share/app.mosspit.client/mosspit.db`.
- When an update changes the database's format, Mosspit first makes a copy of it beside it, named `mosspit.db.before-v<N>`, where `<N>` is the number of the old format. Mosspit does not delete these copies, so conversations you delete later are still in them.
- API keys are kept in your desktop's key store, never in the database. Every call to a backend is made from the app's Rust core, so keys never reach the window that draws the interface.
- A Hermes server keeps its own copy of every conversation held on it. So does Codex for a bot on your ChatGPT subscription, Claude Code for a bot on it, and a command-line agent for each bot that runs on it. An OpenAI-compatible server is sent the whole conversation each turn and Mosspit keeps it. When a bot moves to another backend, the earlier conversation is sent to the new one with your next message, and what the old one kept stays there.
- Codex keeps your ChatGPT sign-in itself. Mosspit only asks it whether you are signed in, which plan you have and how much of your usage limits is used, and keeps none of that.
- Claude Code keeps its own sign-in and settings. Mosspit only starts it, with a fixed list of arguments and the bot's model, thinking effort, instructions and conversation, and asks it whether you are signed in, which plan you have and how much of your usage limits is used. It reads nothing in Claude Code's configuration folder, keeps none of what it is told about your account, and stops each Claude Code it started ten minutes after its last turn and when Mosspit quits.
- A command-line agent keeps its own sign-in. Mosspit only starts it, with no arguments but the ones it needs or the ones you allowed, and reads none of its settings, sign-in files or tokens.
- Mosspit talks only to the backends you connect, and to GitHub to check for updates. There is no telemetry. A ChatGPT backend is Codex on this computer, which talks to OpenAI itself, and a Claude Code backend is Claude Code on this computer, which talks to Anthropic itself.
- Each message a bot is sent carries its name, role and instructions, and a note from its backend saying it is running in Mosspit, what Mosspit shows and today's date. To read, change or switch off that note, open **Backends** and press **What bots are told**.
- The log at `~/.local/share/app.mosspit.client/logs/mosspit.log` records only ids, counts, status codes and fixed words, never what you, a bot or a server wrote.

## Not there yet

- Linux on x86_64 only, and English only.
- Attachments are PNG and JPEG images and text files of up to 200 KB. There are no PDFs or other documents. Other image types are turned into PNG or JPEG first.
- There is no search. **Find** narrows the list by bot name, role and conversation title, not by what was said.
- No way to export a conversation.
- Bots on an OpenAI-compatible server only chat: they have no tools and never ask for approval. A message sent while one is replying waits until it finishes, and **Stop** closes the connection without telling the server.
- A reply cannot show pictures. An image in a reply appears as a link, and HTML and maths notation appear as plain text.
- Mosspit cannot fetch files from the machine Hermes runs on. A bot has to give a path or put the contents in its reply.
- Schedules run only while Mosspit is running. A missed run can start when Mosspit next opens, or be skipped.
- A bot on a command-line agent can't be sent a message while it works: the message waits until its reply is done. When an agent can't pick up an earlier conversation after Mosspit restarts, it starts a fresh session and the conversation says so. Its cost is the price the agent reports, if it reports one.
- A bot on Claude Code can't be told to always allow a tool. Allow it once or for the session, or add it to your own Claude Code settings.
- Hermes's own cron jobs and their results are not shown, and the MCP servers set up on Hermes are not listed.

## Keys

| Keys | Does |
| --- | --- |
| Ctrl+N | New bot |
| Ctrl+Shift+N | New conversation with the bot on screen |
| Ctrl+K | Find a bot |
| Ctrl+J | Go to the next request waiting on you |
| Enter | Send. Shift+Enter starts a new line |
| Up | Edit your last message, from an empty message box |
| Ctrl+O | Attach files |
| Ctrl+Shift+S | Stop the bot |
| Y, Shift+Y, N | Allow once, always allow, or deny a request. Esc leaves the message box first |
| Ctrl+Shift+C | Copy the bot's last reply |
| Ctrl+I | Show or hide the inspector |
| Ctrl+Q | Quit Mosspit |

**Settings** lists these too, under **Keyboard**.

## When something goes wrong

Open **Settings** at the foot of the bot list and go to **Problems**. **Copy details** puts a report of your Mosspit version, your system and the end of the log on the clipboard, without your messages, files, keys or server addresses. **Open the log folder** shows the log itself, and **Report a problem** opens a new issue on GitHub, where you can paste the details.

## Building it yourself

See [docs/DEVELOPING.md](docs/DEVELOPING.md).

## License

MIT. See [LICENSE](LICENSE).

Mosspit is an independent project, not made by or affiliated with the makers of the tools it can run.
