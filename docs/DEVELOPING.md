# Developing Mosspit

Mosspit is built with Tauri 2 and SvelteKit (Svelte 5) in single-page mode, with a Rust core that owns connections, stored events and all logic. The Svelte interface draws views and sends intents, and the Tauri shell wires the two together.

There are five kinds of backend. Hermes's API server and OpenAI-compatible model servers are reached over HTTP. A ChatGPT subscription is reached through OpenAI's Codex tool: the core starts `codex app-server` with that one fixed argument, speaks its JSON-RPC protocol over the process's standard input and output, and stops it when Mosspit quits. Every call is made from the Rust core, so API keys never reach the webview, and Mosspit never sees the ChatGPT account's password or tokens.

Claude Code is the person's own installed copy, signed in through Claude Code itself. The core starts the unmodified `claude` program in the bot's folder with only the arguments that `arguments` in `crates/core/src/adapters/claude/launch.rs` produces, speaks its stream-json protocol over the process's standard input and output, and answers its permission requests over the same pipes. Each conversation has its own process, which is stopped ten minutes after its last turn and when Mosspit quits. Mosspit offers no sign-in, never reads or writes Claude Code's configuration folder, and keeps the account's plan and usage only in memory, with no e-mail address or organisation. The two choices of what a bot may do map to Claude Code's `manual` and `acceptEdits` permission modes, and the person's own Claude Code settings still apply. A message sent while a command runs joins the running turn; one sent while a reply is written is run by Claude Code as soon as the turn ends, and the engine's next turn follows that run instead of writing the message again. The adapter's tests replay two recorded exchanges with a real Claude Code through a process held in memory.

Other AI subscriptions are reached through their vendors' own command-line agents, over the Agent Client Protocol. The core starts the unmodified program with only the fixed arguments listed for that agent in `crates/core/src/adapters/acp/agents.rs`, or with a command line the person typed for another agent, speaks JSON-RPC 2.0 to it over its standard input and output, and offers it no file system and no terminal. One process serves every session of a backend. The agent keeps its own sign-in, and Mosspit never reads its settings or tokens. The agent decides when to ask permission, and Mosspit shows every request with only the choices the agent offered. The adapter's tests replay two recorded exchanges with a real agent through an agent held in memory.

A program the person typed, for another agent, a named agent kept somewhere unusual, Codex or Claude Code, runs only after the person allows it in a native GTK dialog the shell draws outside the webview. The core only accepts an `ApprovedCommand`, which the shell makes after that dialog and which can't be sent from the webview.

A bot on Codex runs commands on this computer. It may do one of two things in its folder, each mapped to one fixed Codex sandbox and approval policy: read, with `read-only` and `untrusted`, or read and change files, with `workspace-write` and `on-request`. Any other stored value is refused, and no approval is ever answered for the person. The Codex adapter's tests replay a recorded exchange through an app server held in memory, so they never start Codex.

## Platforms

Linux comes first, then Android, then Windows and macOS.

| Platform | Status | Bundles |
| --- | --- | --- |
| Linux | Released, from 0.1.0 | deb, rpm, AppImage |
| Android | Next | APK, AAB |
| Windows | Later | MSI, NSIS |
| macOS | Later | app, dmg |

## Requirements

On Fedora:

```sh
sudo dnf install webkit2gtk4.1-devel openssl-devel libappindicator-gtk3-devel librsvg2-devel gtk3-devel
```

On other distributions, see the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). CI on Ubuntu installs `build-essential file libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libxdo-dev libssl-dev libdbus-1-dev pkg-config patchelf`. You also need Rust, Node 24 and pnpm.

## Commands

```sh
pnpm install
pnpm tauri dev      # desktop app with hot reload
pnpm dev            # the UI in a browser on a demo core, at http://127.0.0.1:1420
pnpm check          # Svelte and TypeScript
pnpm test           # UI unit tests
pnpm types          # regenerate TypeScript types from the Rust core
cargo fmt --all
cargo clippy --workspace --all-targets --features mosspit-core/testkit -- -D warnings
cargo test --workspace
pnpm app:build      # Linux bundles in target/release/bundle
node design/icon/build.mjs   # redraw every app icon from the character
node design/readme/build.mjs # redraw the README's figures from the characters
```

`pnpm app:build` signs the update packages, so it needs `TAURI_SIGNING_PRIVATE_KEY` set. Without the key, build with `pnpm app:build --no-sign`.

The demo core under `pnpm dev` is made up. Add `?long=N` to the address to give Wren's open conversation N turns, and open `/dev/markdown` to see how a reply's Markdown renders.

Only one Mosspit runs at a time, and opening it again shows the one already running. Set `MOSSPIT_SECOND_COPY=1` to let a development copy start beside it. That copy must be given its own data folder, for example with `XDG_DATA_HOME=/tmp/mosspit-dev`. A copy started on a data folder already in use says so and exits.

The icons are drawn for each size by `design/icon/build.mjs`. Running `pnpm tauri icon` on its own replaces the small sizes with plain downscales, so use the script.

The README's figures are drawn by `design/readme/build.mjs` from the same character code, so run it after changing how a bot looks or moves; it needs Python 3 with fontTools and brotli.

## Trying the core on its own

To try the core against a backend without the app:

```sh
MOSSPIT_API_KEY=... cargo run -p mosspit-core --example chat -- \
  --base-url http://HOST:PORT/v1 --model MODEL "Say hi"
MOSSPIT_API_KEY=... cargo run -p mosspit-core --example chat -- \
  --kind hermes --base-url http://HOST:8642 "Say hi"
```

## Checks run by hand

Two checks run only by hand, against a real Hermes API server: resuming a dropped stream, and that a denied command never runs. The second needs a server that asks before dangerous commands and a folder both it and the test can reach.

```sh
MOSSPIT_LIVE_HERMES_URL=http://HOST:8642 MOSSPIT_LIVE_HERMES_KEY=... \
  MOSSPIT_LIVE_HERMES_WORKDIR=/some/shared/folder \
  cargo test -p mosspit-core --test live_hermes -- --ignored --test-threads 1
```

A second set checks that a bot's role and instructions shape real replies, that a try-out follows the draft, that an interview asks and drafts, that a new conversation starts fresh, and that a bot knows it is in Mosspit and what day it is. It runs on a Hermes server, an OpenAI-compatible server, or both:

```sh
MOSSPIT_LIVE_HERMES_URL=http://HOST:8642 MOSSPIT_LIVE_HERMES_KEY=... \
MOSSPIT_LIVE_CHAT_URL=http://HOST:PORT/v1 MOSSPIT_LIVE_CHAT_KEY=... MOSSPIT_LIVE_CHAT_MODEL=... \
  cargo test -p mosspit-core --test live_identity -- --ignored --test-threads 1
```

A third drives the Claude Code adapter against the Claude Code installed and signed in on this computer: reading the account, instructions reaching the bot, a command that asks first, a refusal, a message sent while a command runs, allowing for the session, stop, and a new process carrying a conversation on with changed instructions. It spends the account's own usage on a few short turns.

```sh
MOSSPIT_LIVE_CLAUDE=1 cargo test -p mosspit-core --test live_claude -- --ignored --nocapture
```

A fourth measures a long conversation in the core. `MOSSPIT_LONG_TURNS` sets the number of turns.

```sh
cargo test --release -p mosspit-core --test long_conversation -- --ignored --nocapture
```

Every night the Upstream workflow checks that Hermes's source still has the routes and events listed in `crates/core/tests/fixtures/hermes/upstream.txt`.

When Android work starts, set `ANDROID_HOME` and `NDK_HOME`, then run `pnpm tauri android init`.

## Updates

The deb, rpm and AppImage builds update themselves. When Mosspit starts and every six hours, it fetches `latest.json` from the newest release on GitHub. Like any web request it shows GitHub your IP address, but it sends nothing about you or your bots. A new version is offered in the status bar and in Settings, which opens from the bottom right.

Installing restarts Mosspit. A bot on Hermes picks its run back up afterwards. A bot on a plain chat backend would lose the turn it is in, so Mosspit says how many would first, and can wait until they finish. With "Install updates automatically" on, it downloads the update at once and restarts when no bot would lose its turn. Every package is signed, and the app refuses one whose signature does not match.

A Flatpak or mobile build is updated by its store, and its Settings say so.

## Releasing

1. Set the same version in `package.json` and `src-tauri/Cargo.toml`. Tauri reads the version from `Cargo.toml`.
2. Publish a GitHub release whose tag is the version with a `v` in front, such as `v0.2.0`, and write its notes. The first line of the notes is shown in the app.
3. The Release workflow checks the tag matches both versions, builds and signs the Linux packages, attaches them with their `.sig` files, then attaches `latest.json`.

The workflow needs two repository secrets: `TAURI_SIGNING_PRIVATE_KEY`, the private key, and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, its password. The matching public key is `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`. A release signed with any other key will not install.

To attach packages to an existing release again, run the Release workflow by hand with its tag.

## Layout

```text
crates/core/         the Rust core, with no UI code
  src/backend.rs     the interface every backend adapter implements
  src/adapters/      Hermes API server, OpenAI-compatible chat, Codex's app server, Claude Code and command-line agents, and the shared HTTP helpers
  src/adapters/local/  what the local programs share: finding and starting a program, JSON-RPC over its pipes, a typed command and its approval
  src/adapters/codex/  finding and starting Codex, its protocol, a turn's events, the account and the two choices
  src/adapters/claude/  finding and starting Claude Code and its only arguments, one running process, the account and usage limits, and a turn's events
  src/adapters/acp/  the named agents, an agent's sessions and options, and a turn's events
  src/attachment.rs  what can be attached to a message, and the text a model gets for it
  src/event.rs       the shared events adapters translate into
  src/engine.rs      runs turns and tells the UI what changed
  src/engine/hermes.rs  a Hermes server's own conversations and the bots it hosts
  src/engine/codex.rs   a ChatGPT backend: finding Codex, signing in, and each bot's folder
  src/engine/claude.rs  a Claude Code backend: finding it, the account, each turn's cost, and stopping it
  src/engine/acp.rs     a command-line agent backend: finding the agent, its options, each bot's folder
  src/engine/local.rs   the commands the person allowed, and the bots' folders
  src/engine/schedules.rs  schedules: the scheduler's pass, runs and their conversations
  src/engine/moving.rs  moving a bot to another backend or model, and how its conversations follow
  src/schedule.rs    when a schedule's rule comes due, and the rule in words
  src/thread.rs      turns stored events into the rows of a conversation
  src/handover.rs    the conversation so far, as handed to a backend that starts a new session in it
  src/run_state.rs   turns events into the run state the UI shows
  src/view.rs        what the UI draws
  src/cost.rs        prices and cost
  src/store.rs       the SQLite database, with schedules in src/store/schedules.rs
  src/keys.rs        API keys in the system key store
  src/identity.rs    a bot's name, role and instructions, and what they send with the note off
  src/interview.rs   the interview that drafts a bot's role and instructions
  src/situation.rs   what every turn is sent first: the identity, the backend's note about Mosspit, a schedule's run
  src/notify.rs      which moments become desktop notifications, and their text
  src/reveal.rs      text read before allowing something, with hidden characters written out
  src/log.rs         the app's log, which takes no text a person, model or server wrote
  src/ids.rs         one id type per kind
  src/testkit.rs     a scripted fake backend server for tests
  tests/             recorded Hermes streams, checks against a real server or Claude Code, and the long conversation measure
  examples/chat.rs   one chat turn through the core, from the command line
src-tauri/           the Tauri shell: commands, the dialog that allows a typed program, the update channel, notifications, copied files,
                     running in the background and at login, the log file, and problem details
src/
  lib/core/          the typed API to the core, generated types, and a demo core for browsers
  lib/app.svelte.ts  the UI's live state
  lib/components/    bot list, Hermes and Schedules sections, thread, request dock, dialogs, inspector, status bar
  lib/attach/        attaching images and files: reading them, the tray, the viewer
  lib/markdown/      renders a bot's reply as Markdown, with highlighted code
  lib/critter/       moss ball drawing and its Svelte component
  lib/styles/        design tokens for both themes and both densities
  routes/            the app shell, and a Markdown preview at /dev/markdown under pnpm dev
design/              the scripts that draw the app icons and the README's figures
docs/                this guide, and the screenshots and figures the README shows
.github/             CI, the release workflow, a nightly check that Hermes still has what Mosspit uses,
                     and the scripts for that check and for latest.json
```
