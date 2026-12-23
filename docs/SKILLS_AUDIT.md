# Skills audit

On 2026-12-22 the 20 skills that had grown on a Galaxy A10e running Chelus Legacy were checked against the current program: 14 in use and 6 archived. What was worth keeping became part of the starter set, rewritten for any device and with everything personal removed. The rest was dropped, with the reason below.

The starter set lives in [`skills/`](../skills/) and is compiled into the binary (`STARTER_FILES` in `src/manage.rs`): 16 skills with 7 reference files, about 52 KB of text. Only each skill's name and description ride in the prompt.

## What a starter skill has to be

- **For every device.** It checks what it runs on instead of assuming a phone.
- **Usable on a fresh install.** No account, no key and no program that has to be there first. What needs one goes into a reference file of a skill that stands without it.
- **True of this Chelus:** its tools, commands and limits as they are in `src/`.
- **Something a model gets wrong without it.** General advice is left out.
- **Clean.** No names, addresses, accounts, private paths or incidents. Tests run each file through the same scanner and linter as skills the agent writes.

## The 20 harvested skills

| Skill | Verdict | Why, and what happened to it |
|---|---|---|
| `research/arxiv` | Kept, cleaned | Already a starter. A remark about one phone's address became a general one |
| `research/grounded-citations` | Kept | Already a starter; nothing to change |
| `software/systematic-debugging` | Kept, cleaned | Already a starter. Its Termux hints now apply to any system, with Android's named as such |
| `web/blocked-page-recovery` | Kept | Already a starter; nothing to change |
| `phone/web-search` | Cleaned, moved to `web/web-search` | Good habits. Removed: a paid scraping service, how to look up its account, and "this phone is slow". Its GitHub notes stay as a reference file, now with releases and issues |
| `phone/termux-background-liveness` | Rewritten as `device/keep-it-running` | The method was sound, the facts were one phone's. Now covers systemd, Termux, the Chelus app and plain Linux, with Android 12's process limit, which the original could rule out only for its own phone |
| `phone/phone-capability-checks` | Rewritten as `device/device-check` | The idea "look, don't guess" stays. The device's own inventory, its account lookups and its local-model setup went. Android and pairing adb with itself are one reference file; Kindle, boards and BusyBox are a new one |
| `chelus/chelus-codebase` | Rewritten as `chelus/chelus-guide` | It described the Python edition's source, which the agent no longer runs. The need behind it, Chelus knowing itself, is met by a guide to the current program with a command list. Its notes on adding and reviewing skills survive as a reference file |
| `email/agentmail` | Merged into `web/call-an-api` | 5 reference files for a service that needs an account, two of them (webhooks, WebSockets) for servers with a public address. What an agent on a small device needs fits on one page: `references/agentmail.md` |
| `vercel/deploy-to-vercel` | Merged into `web/call-an-api` | Written for other agents' sandboxes, and needs Node and an account. One page remains: `references/vercel.md` |
| `vercel/vercel-cli-with-tokens` | Merged, same page | Its one lasting point is that the token belongs in the environment, not on the command line |
| `vercel/vercel-workflow` | Dropped | Documentation of one company's programming library. Not something an agent on an old phone does; the current documentation is a `web_fetch` away |
| `vercel/web-design-guidelines` | Dropped | A pointer to a checklist on the web for reviewing web interfaces. Too narrow for every install |
| `design/popular-web-designs` | Dropped | 54 style sheets of well-known sites, about 900 KB, for a binary of 5 MB, and it relies on tools Chelus doesn't have |
| `agentmail-email` (archived) | Dropped | An older version of the same, tied to one mailbox |
| `agentmail_32bit` (archived) | Merged | It found out that the service's own program doesn't run on 32-bit Android and that the plain API does. That is in `references/agentmail.md`; its Python helper is replaced by curl, which needs less |
| `scheduled-jobs` (archived) | Revived as `chelus/scheduled-jobs` | Its rules on complete prompts and `[SILENT]` are the ones models break. Corrected: jobs also run in the Android app, and scripts can run without a model |
| `secret-scrub` (archived) | Revived as `security/secret-scrub` | Careful and rarely known. Added what it lacked: replace the secret first, and git keeps old versions. A `&&` that could leave the file untouched is gone |
| `telegram-bot-api` (archived) | Dropped | The bridge is built in. Calling the bot's API next to it takes messages away from it |
| `owner-c-projects` (archived) | Dropped | One person's projects. Belongs in that person's notes |

## New

| Skill | Why |
|---|---|
| `knowledge/notes` | The notes tools had no skill. Which of the six to use when, what makes a note worth finding, and what stays out |
| `knowledge/long-documents` | Tool output is cut off, and steps for each message are limited. How to read something long anyway, and say honestly what wasn't read |
| `device/free-up-space` | The most common ailment of old devices |
| `device/install-software` | Which way fits which system, including a Debian container on Android for programs that need ordinary Linux |
| `software/write-a-script` | The other everyday task, with the traps of Android and BusyBox |
| `web/call-an-api` | What every service with a key has in common. Holds the two pages above |

## How installs get them

A new install gets all of them. An existing one gets those it was never offered, once, the first time an updated Chelus starts. The list of what was offered is `.starters_seeded` in the data folder. A starter the owner deleted doesn't come back, an edited one is never overwritten, and a skill of the owner's with the same name keeps its place. The other side of that: an improved text of a starter that is already installed doesn't arrive by itself. Delete the skill and run `chelus skills install-starters` to get it.

## Not checked

The skills were checked against the source and by tests, not by scored conversations with a model. The Kindle, systemd and board advice has not been tried on those devices as a skill. `references/agentmail.md` and `references/vercel.md` were condensed from the harvested texts and have not been run.
