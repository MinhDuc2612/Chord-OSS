# UAS Chord

An app that runs AI agents on your own computer. You give it work and watch. It asks before anything risky.
For Mac, Windows and Linux, and in a browser or on your phone.

![Chord asks before it runs a command](site/media/ask-light.webp)

Chord is new. [CHECKLIST.md](CHECKLIST.md) says what was tried and what was not. For example, nobody has run
the Windows app on Windows yet. An agent can run commands on your computer, so read what it asks before you allow it.

Built on [OpenFANG](https://github.com/RightNow-AI/openfang) v0.6.9 (see `NOTICE` and `UPSTREAM_COMMIT`).

## Start

1. Start your local model server on `http://127.0.0.1:8080` (llama.cpp). You can pick another provider in Settings.
2. Build and open the app. You need [Rust](https://rustup.rs) and [Node.js](https://nodejs.org). On a Mac:

```bash
cd crates/openfang-desktop
npx @tauri-apps/cli@2 build --bundles app
open "../../target/release/bundle/macos/UAS Chord.app"
```

Your data is in `~/.chord`.

## What was added to OpenFANG

| Feature | Where |
|---|---|
| Safety gate: safe actions run, risky ones ask, some are always blocked | `crates/openfang-runtime/src/gate.rs` |
| Screen: read, click, type | `crates/openfang-runtime/src/screen.rs`, `helper/screen.swift` |
| Runs tool calls early, runs scripts, finds tools and skills | `crates/openfang-runtime/src/calls.rs`, `script.rs`, `pick.rs` |
| Safety test: 115 risky actions, 0 may run | `crates/openfang-runtime/tests/safety_eval.rs` |
| Link to UAS | `crates/openfang-runtime/src/uas.rs` |
| Morning brief, file watches, learned skills | `crates/openfang-kernel/src/proactive.rs` |
| The whole look, and the brand logos | `crates/openfang-api/static/css`, `static/js/logos.js` |
| Word search over memories (works with no embedding model) | `crates/openfang-memory/src/semantic.rs` |

To let Chord work in GitHub, Slack, Notion and others: open Apps, press the app, paste the key. Keys go in a locked file.

A limit for one task is in Settings, Limits.

To give work to [UAS](https://github.com/MinhDuc2612/UAS-Universal-Agent-System), use the word "uas" in your message, for example
"uas, fix the tests in ~/my-site". It works in the folder that you name, or in
the agent's own folder. You approve its changes on the Approvals page.

To save what an agent just did as a skill, type `/learn name` in the chat.

To see and steer all UAS chats from Chord, open More, UAS, and press "Turn on".
You can read along live, write, answer its questions, and stop it. It is off
until you turn it on. Chord works without UAS, and UAS works without Chord.
Chord cannot give UAS an "always allow", and never shows its key.

Your agents can also think with the models of UAS. On the same page, under "AI
models from UAS", sign in to a ChatGPT plan, or use a Copilot plan. No key is
needed. Then choose a model with `uas/` in its name in the model menu of a chat.
UAS keeps the keys and sign-ins, and its spending limit counts. This needs a UAS
that can lend models (`POST /api/v1/models/chat`). That UAS is not released yet.

## In a browser or on your phone

Your computer is the server. Other devices need only a browser.

Settings, Other devices, "Connect a device". On a phone, scan the picture. On
another computer, open the link. The computer with Chord must be on and awake.

- Access is off until you press the button. It opens port 47322 for your
  home network and Tailscale only, never for the open internet. macOS can ask
  if Chord may accept connections.
- A person that you let in can do all that you can do, also run commands on your
  computer. There are no separate accounts.
- Each device has its own key. Remove a device and it is out within seconds.
- On Wi-Fi the page uses plain `http`. Use it at home only. In other places use
  Tailscale, which protects the connection.
- If your computer gets a new address, connect again.
- Another device cannot add devices, turn the link to UAS on or off, or shut
  Chord down.
- Not there: messages while Chord is closed on the phone, and voice on Wi-Fi.

## Installers and website

```bash
scripts/mac-installers.sh               # both Mac files, on a Mac
scripts/docker-installers.sh windows    # builds the last commit
scripts/docker-installers.sh linux
```

The files go to `site/download`, which is not in git. The website is the folder
`site`: plain files, for any web host. The files have no paid certificate, so
the computer warns one time.

## Check

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Your own files in `~/.chord`

- `desk.json`: your rules, goals, instructions and the library list. No passwords.
- `vault.enc`: saved passwords, encrypted.
- `hooks.json`: your own checks. Example, stop every tool call that names `prod`:

```json
[{"event": "before_tool_call", "command": "if grep -q prod; then echo 'not on prod'; exit 1; fi"}]
```

  The command gets the action as JSON on its input. If it ends with an error, the
  action does not run. Events: `before_prompt_build`, `before_tool_call`,
  `after_tool_call`, `agent_loop_end`. Chord does not start if this file or
  `desk.json` is damaged, so a safety rule cannot go away without you knowing.

What is built, checked and left out: [CHECKLIST.md](CHECKLIST.md)

## Logos

The logos show which app or AI maker a thing belongs to. They are marks of their owners. The files come from:
Simple Icons and gilbarbara/logos (CC0), Lobe Icons, Ant Design and TDesign (MIT), Dashboard Icons (Apache-2.0),
selfh.st icons (CC BY 4.0: llama.cpp, Lemonade), and the brands' own sites (Pumble, Flock, Twist, Nostr, Requesty).

## Help and licence

To help, read [CONTRIBUTING.md](CONTRIBUTING.md). To report a security problem, read [SECURITY.md](SECURITY.md).

You can use Chord under the [Apache License 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your choice.
It contains work of the OpenFang and Freefall projects, see [NOTICE](NOTICE).
