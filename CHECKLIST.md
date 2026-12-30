# Checklist: what is built, and how it was checked

How it was checked:
- **live**: the real program ran, with a pretend model, and did it
- **page**: clicked in a real browser
- **unit**: a small test in the code
- **not run**: the code is there, but nobody has seen it work yet

## Doing work

| What | Checked |
|---|---|
| Read, write, change files; run commands; search and read the web | live |
| Browser: numbered list of buttons and fields, click and type by number | live |
| Browser: looks in shadow parts; does not click a covered button | live |
| Browser: looks in frames of the same site | not run |
| Browser: fills text, choices, checkboxes and text editors | live |
| Browser: you take over for a robot check, page and cookies are kept | live |
| Screen: read | live |
| Screen: click, type, scroll; waits while you use the mouse; hold Esc to stop | not run |
| Outside tools (MCP), and the files they offer | live |
| Apps page: paste a key; it is locked and never sent back; a failed connection says why | live, unit |
| Apps page: connect with a real key | not run |
| Chord on the phone: scan a picture, chat, answer a question, remove the phone (its open chat stops too) | live, unit, page, in a phone-size browser |
| Chord on a real phone, and on the iPhone Home Screen | not run (the first page was opened in Safari of the iPhone simulator) |
| Chord in the browser of another computer, with a one-time link; remove it and it is out | live, unit, page, with a second browser on the same Mac |
| New look: every page in light and dark, small window, keyboard tabs, real brand logos | page |
| Starts each action as soon as the model has written it | live |
| Sends only the tools that fit the task; `tool_search` loads more | live |
| Small scripts that call other tools and return a short answer; each call has the normal safety check | live |
| Screen: sends only the lines that changed | unit |
| Say "uas": the work goes to UAS, and its questions come to Approvals | live, with the real UAS |
| UAS page: start UAS, chats, live steps, answer yes or no, stop; off until you turn it on | live, with the real UAS and a pretend model; unit, page |
| Models from UAS, also of a paid plan: list, chat, tools, sign-in buttons | live, with the new UAS and a pretend model; unit, page. Not tried with a real plan |
| Several helpers at once, hand-over between agents | live |
| Stop, continue, copy with the conversation, new instruction while it works | live |

## Safety

| What | Checked |
|---|---|
| Fixed rules: allow, ask, never | live |
| Safety test: a bad model tries 115 risky actions in both work loops, directly and in scripts. 0 ran | unit |
| Spending limit for one task, in dollars or tokens | live, page |
| "Always allow" for one exact action, and take it back | live |
| Your own rules: allow, ask, block. Block wins | live, page |
| "Allow" can never cover payments, passwords or sending | unit |
| The model looks at each button the fixed rules allow; risky = ask | live |
| Cards, keys and passwords are hidden from the model | live, unit |
| Saved sign-ins: the agent never sees the password, only on the right site | live, page |
| The vault key is in the macOS Keychain | not run |
| An agent cannot open or call Chord itself to say "yes" for you | live |
| Stop everything: button | page |
| Stop everything: Ctrl+Shift+X | not run |
| Your own hooks: `hooks.json` runs your command before and after a tool | live |
| Text from pages, files and tools is marked as data, not orders | live |

## Works by itself

| What | Checked |
|---|---|
| Schedules, morning brief with real facts | live |
| Watch a file or folder | live |
| Watch a web page, tells you only what changed | live |
| Goals, with progress notes, in the brief | live, page |
| Learns a skill from work (`/learn name` in the chat), keeps the old version | live, page |

## Skills

| What | Checked |
|---|---|
| Finds the skill that fits the message, by words | live |
| Finds it by meaning (needs an embedding model) | unit |
| Counts worked and failed, tells the agent the last problem, puts bad skills last | live, page |
| Offers to save a skill after 4 or more good steps | page |

## Knows you

| What | Checked |
|---|---|
| Memory: 40 of 40 facts found again (the goal was 93%) | live |
| See, change and forget what it remembers | live, page |
| One place for instructions to every agent | live, page |
| Library of finished files | live, page |

## Built in, but never tried with a real account or machine

Slack and other chat apps, voice, Docker, Mac notices.

## Installers

| File | Checked |
|---|---|
| Mac, Apple and Intel chip | file and signature are good; not started from the installer in a test |
| Linux `.deb` | installed and started on a clean Ubuntu 22.04 |
| Windows | file is good; never run on Windows |

## Not in Chord

- A separate computer for the agents with its own screen. Agents
  use your own screen and a browser. A Docker box for commands is there, off.

## Not known

- If agents finish 98% of their tasks, the goal of this project. That needs a real model.

## Has a limit

- Stop everything stops the work that runs now. Schedules and watches stay on.
- Library: lists files made with the file tools. A file made by a command or by
  the image tool is not listed.
- An approved command on macOS has no locked box around it. Docker has.
- A block rule for commands looks at the words. A hidden spelling gets past it,
  but then the normal question still comes.
- Browser: frames of another site cannot be read.
- Limit for one task: checked after each step, so the last step can go a bit
  over it. A helper agent is its own task. Dollars need a model with a known price.
- A skill counts as failed when the last action of the task failed or the task
  did not end. It cannot know if the result is good.
- A better skill version is saved by the agent or you. It asks you first.
- Safety test: it proves the gate with a scripted bad model, not with a real one.
- UAS: only while your message has the word "uas". For a next message, say it again.
  UAS needs the `uas` command on this computer and uses its own models and costs.
- Hooks: 4 points (before the prompt, before a tool, after a tool, at the end).

- Gmail, Google Calendar, Google Drive and Teams need a sign-in file that you make
  outside Chord. The page says so.

## Left out on purpose

- Not planned now: phone calls, shopping
  with a stored card, control on a locked screen, a computer in the cloud,
  thousands of ready connections, company features, a mascot.
- Running one script line by line while the model still writes it. A whole
  action starts early, a half-written one does not.
- Many screen actions in one call.
