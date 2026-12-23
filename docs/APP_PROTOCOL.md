# How the Android app talks to Chelus

Protocol version **1**. The app runs `chelus app` as a child process and exchanges one JSON object per line over its stdin and stdout. There is no port and no socket, so no other app can reach it.

One rule shapes the rest: **this is one app, not a chat and a terminal glued together.** Chat and terminal share a home, an environment and a current folder. Commands Chelus runs show up in the terminal live, and the terminal's screen can be handed to chat.

## The pipe

- UTF-8, one object per line, `\n` at the end, no newlines inside. A line to Chelus may be up to 1 MiB.
- The app sends **requests**: `{"id":1,"method":"chat.send","params":{…}}`. `id` is a number or a string.
- Chelus sends **answers**: `{"id":1,"result":{…}}` or `{"id":1,"error":{"type":"busy","message":"…"}}`. Answers can come back out of order, because slow ones don't hold up quick ones.
- Chelus sends **events** at any time: `{"event":"reply.delta",…}`. Ignore events and fields you don't know.
- Read stdout on its own thread and never stop reading, or Chelus will wait for you. stderr is a log for people, not part of the protocol.
- Times are Unix seconds, as numbers that may have a fraction. Sizes are bytes.
- Closing stdin (or `quit`) ends Chelus within a few seconds: running turns are stopped and saved, an open approval stays open for next time, then the process exits. That is also **sleep**: nothing runs and no battery goes. Waking up means starting the process again.

Start it with the same environment as the terminal's shell (`HOME`, `PREFIX`, `PATH`, `TMPDIR`, `LANG`), and both halves see the same programs and files. Only one app process can use the data at a time: a second one waits up to 4 seconds for the first to leave, then answers `hello` with `busy`.

## Hello

The first request. Its answer holds enough to draw the first screen.

```json
{"id":1,"method":"hello","params":{"protocol":1,"app":"0.1.0","folder":"/data/data/…/home"}}
{"id":1,"result":{"protocol":1,"chelus":"0.9.0","home":"/data/data/…/home","folder":"/data/data/…/home","shell":"/data/data/…/usr/bin/sh",
  "model":{"provider":"codex","provider_name":"ChatGPT (Codex OAuth)","model":"gpt-6-luna","reasoning":"medium","ready":true},
  "session":12,"running":[],"approvals":[],"next_job_at":1797969600.0,
  "counts":{"notes":38,"skills":4,"jobs":3,"changes":0},
  "memory":{"used":1640,"limit":2200},"user":{"used":890,"limit":1375},"telegram":false}}
```

`session` is the conversation to show first: the latest one, or a new one if there is none. `model.ready:false` means first run isn't finished; `model.problem` is then an error object. `state` returns the same answer again later.

## Chat

A **session** is a conversation. A **turn** is one message and everything Chelus does about it; its id is `"<session>.<number>"`. A **step** is one tool call; its id is `"<turn>.<number>"`. The ids are the same after a restart.

| Method | Params | Result |
| --- | --- | --- |
| `chat.list` | `limit?`, `query?` | `sessions:[{id,title,updated,messages,origin,snippet?}]`, newest first. `origin` is `""` or `"cron"`; `snippet` is where the words of `query` were said. Empty ones aren't listed |
| `chat.new` | | `session`; an unused one is given again |
| `chat.open` | `session`, `limit?`, `before?` | `session,title,summarized,running,items:[…],more`, see below |
| `chat.rename` | `session`, `title` | |
| `chat.delete` | `session` | `busy` while it is working |
| `chat.send` | `session`, `text`, `terminal?`, `image?` | `turn` |
| `chat.stop` | `session` | `stopping` (false when nothing was running) |

`terminal` is "ask about this": `{"text":"what's on screen","folder":"~/chelus-site"}`. Chelus gets it as material and not as instructions, trimmed to its last 8,000 characters and with secrets masked. A message that starts with `/learn` turns something into a skill, as in the terminal. `image` is `{"path":"…"}`, a JPEG, PNG, WebP or GIF up to 10 MiB that the app has already saved.

`chat.open` items, oldest first:

```json
{"kind":"you","turn":"12.3","text":"What's eating my storage?","at":1797890000.0,"terminal":{"folder":"~","lines":24}}
{"kind":"step","turn":"12.3","step":"12.3.1","tool":"run_shell","title":"df -h /data","status":"done","summary":"6.1 GB free of 256 GB","approval":{"choice":"once"}}
{"kind":"chelus","turn":"12.3","text":"Your Downloads folder, mostly.","at":1797890020.0}
{"kind":"notice","turn":"12.3","text":"You stopped this.","at":1797890021.0}
```

`limit` counts turns (30 if left out). `more:true` means there are earlier ones: ask again with `before` set to the oldest turn you have. A step's `status` is `done`, `failed`, `denied`, `running`, `waiting` (an approval is open) or `not_run`. `approval` is there for a week if the step was asked about.

### A turn, as events

```json
{"event":"turn.start","turn":"12.3","session":12}
{"event":"thinking.delta","turn":"12.3","part":1,"text":"They want to know…"}
{"event":"reply.delta","turn":"12.3","part":1,"text":"Let me look. "}
{"event":"part.end","turn":"12.3","part":1,"final":false}
{"event":"step.start","turn":"12.3","session":12,"step":"12.3.1","tool":"run_shell","title":"du -sh ~/storage/*","by":"chelus","command":"du -sh ~/storage/*","folder":"/data/…/home","at":1797890011.2}
{"event":"step.output","step":"12.3.1","text":"4.1G\tdownloads\n"}
{"event":"step.end","turn":"12.3","session":12,"step":"12.3.1","status":"done","summary":"4.1G downloads","exit_code":0,"seconds":0.8}
{"event":"reply.delta","turn":"12.3","part":2,"text":"Your Downloads folder, mostly."}
{"event":"turn.done","turn":"12.3","session":12,"reply":"Your Downloads folder, mostly.","steps":1,"tokens":{"in":5120,"out":210,"cached":4800},"changes":[]}
```

- A turn ends with exactly one of `turn.done`, `turn.stopped` or `turn.failed` (which has `error`). Every turn that `chat.send` returned gets one.
- `part` counts model calls inside the turn. `part.end` with `final:false` means that text was said on the way to a tool.
- `reply.reset {turn,part}` means a connection dropped and the text of that part is starting over: clear it.
- `turn.done.reply` is the whole reply and wins over whatever was streamed. `changes` lists what was remembered or noted, one line each.
- `step.start` means it is really running. A step's `status` is `done`, `failed`, `stopped` or `denied`; a failed one may carry `error_type`. A step that was asked about and refused never starts: it gets only a `step.end` with `denied` (or `stopped`), and its `title`. A skill change asks from inside its step, so there `approval.asked` comes between `step.start` and `step.end`.
- `turn.waiting {turn,retry_at,error,attempt,of}`: the model can't be reached and Chelus will try again by itself. `chat.stop` ends the wait.
- `notice {turn?,session?,kind,text}`: a line worth a small grey row (history was summarized, a loop was cut short, a background review finished).
- `background.done {text}`: a command Chelus had left running in the background has ended.

## Approvals

Chelus stops before a risky step and asks. **Only an `approval.answer` with an id that is still open lets the step run.** No request, setting or flag from the app skips one.

```json
{"event":"approval.asked","approval":{"id":"a_5f0c9e…","turn":"12.3","session":12,"step":"12.3.2","tool":"run_shell",
  "title":"Run a shell command","command":"rm tenrex-*.apk lemux-*.apk","folder":"/data/…/downloads",
  "detail":"$ rm tenrex-*.apk lemux-*.apk\n(timeout: 120s)","reason":"These are five old installers, and deleting them frees 1.6 GB.",
  "choices":[{"id":"once","label":"Allow once"},{"id":"session","label":"Allow risky tools this conversation"},{"id":"always","label":"Always this action"},{"id":"deny","label":"Deny"}],
  "asked_at":1797890100.0,"expires_at":1797891900.0,"hidden_characters":false}}
{"id":9,"method":"approval.answer","params":{"id":"a_5f0c9e…","choice":"once"}}
{"id":9,"result":{"outcome":"allowed","turn":"12.3"}}
{"event":"approval.closed","id":"a_5f0c9e…","turn":"12.3","step":"12.3.2","outcome":"allowed","choice":"once"}
```

- `outcome` is `allowed`, `denied`, `expired` or `stopped`. Silence until `expires_at` (30 minutes) is a no.
- `title`, `command` and `detail` come from Chelus. `reason` is the model's own words, so show it second. `full` is there when `detail` had to shorten a file's content. `hidden_characters:true` means the command holds invisible or direction-changing characters: say so.
- A second answer to the same id gets `already_answered`, a late one gets `expired`, and a choice that wasn't offered gets `bad_request`. None of them runs anything.
- **Restarts.** An open approval is saved. After a restart it is in `hello`'s `approvals`, and answering it picks the turn up where it stopped (`turn.start` with `"resumed":true`). An allowed step runs only if it would still do exactly what was shown; if the file or folder changed meanwhile, Chelus asks again with a new id. The yes itself runs out with the approval, so a step is never run days later. If an allow was saved but the step hadn't begun when Chelus died, the turn picks up by itself after `hello`.
- Sending a new message in that conversation instead closes the old approval as `stopped`.

`approval.list` returns the open ones. `grant.list`, `grant.revoke {id}` and `grant.clear` manage the lasting "session" and "always" permissions, and each returns `grants:[{id,scope,tool,text,session}]`.

## The shared terminal

- The terminal leads. When its shell changes folder, send `shell.folder {"path":"…"}`; Chelus's next command, file path or search starts there. The answer is `{"folder":"…"}`. A command Chelus runs never moves the person's own shell.
- To show Chelus's commands in the terminal, draw every step whose `command` is set: the prompt with `folder` and `by`, then `step.output` as it comes, then `step.end`. When an approval let it through, `step.start` has `"approval":{"choice":"once","at":…}` for the "# allowed once, 17:12" line. Commands from scheduled jobs come the same way with `"by":"job"` and `job`.
- `step.output` is raw text from the program, stdout and stderr together in the order they arrived, so it can hold ANSI colors. It is not masked: it stays on the phone. What goes to the model is masked and shortened.
- After a restart, `shell.history {"limit":50}` returns `commands:[{step,session,by,job?,command,folder,started,ended,exit_code,status,output,approval?}]`, oldest first, with the last 16 KB of each output, secrets masked. The last 200 commands are kept.

## Jobs

| Method | Params | Result |
| --- | --- | --- |
| `job.list` | | `jobs:[{id,name,prompt,schedule,state,next_at,last}]` |
| `job.pause`, `job.resume`, `job.remove` | `job` | `job` |
| `job.run` | `job` | `queued`; `job.start` and `job.done` follow |
| `job.stop` | `job` | `stopping`; ends the run that is under way |
| `job.history` | `job?`, `limit?` | `runs:[…]`, newest first |
| `job.check` | | `next_at` |

A run is `{run,job,name,status,due_at,started_at,finished_at,late_seconds,text,error?,session?}`. `status` is `running`, `ok`, `silent` (nothing to report), `failed`, `missed` or `unknown` (Chelus died during it). `error` has a `type`, so "the phone had no connection" is `offline`; `failed` is a job's own trouble. `last` in `job.list` is the newest run without its `text`. `state` is `scheduled`, `paused`, `completed` or `error`.

Events: `job.start {job,run,name}`, `job.done` with the run, and `job.next {at}` whenever the next due time changes (`null` when there is none). Jobs run one at a time, in the home folder, whatever folder the terminal is in.

**Android:** a sleeping phone stops Chelus's own clock. On every `job.next`, set an exact alarm for `at`; when it fires, take a wake lock and send `job.check`. A check always ends with a `job.next`, after everything that was due has run: that is when to let the wake lock go. Hold one during turns too.

Jobs are created by asking Chelus in chat. A job that needs a risky step can't ask anyone, so that step is denied unless it was allowed with "always".

## Storage and packages

`storage.sizes {"app":29360128}` returns `{"layers":[{"id":"downloads","bytes":…},{"id":"packages","bytes":…},{"id":"base","bytes":…},{"id":"app","bytes":…},{"id":"yours","bytes":…}],"free":…,"total":…,"home_files":…}`. The app passes its own size, since only Android knows it. `yours` is memory, notes, skills and conversations. Other files in the home folder are `home_files` and not in a layer. `storage.clear {"what":"downloads"}` returns `freed`.

Adding a package is two calls, so nothing downloads before the size is on screen:

```json
{"id":20,"method":"package.plan","params":{"action":"install","names":["python"],"lean":true}}
{"id":20,"result":{"plan":"p_91c2…","action":"install","names":["python"],"download":9437184,"installed":48234496,"free_after":6052380672,"fits":true,
  "adds":[{"name":"python","version":"3.13.1","download":8912896,"installed":46137344},{"name":"libffi","version":"3.4.6","download":524288,"installed":2097152}],"removes":[]}}
{"id":21,"method":"package.apply","params":{"plan":"p_91c2…"}}
{"event":"package.output","plan":"p_91c2…","text":"Get:1 …\n"}
{"id":21,"result":{"plan":"p_91c2…","done":true}}
```

`lean:true` (the default) leaves out recommended extras such as pip's compiler. `action:"remove"` plans a removal; base packages can't be removed. If the answer would differ by the time of `package.apply`, it fails with `plan_changed`, nothing is installed, and the error's `plan` holds the new answer, ready to apply. A plan can be applied once. Without `PREFIX` all of this is `unsupported`. `package.list` returns what was added on top of the base.

## First run

| Method | Params | Result |
| --- | --- | --- |
| `base.unpack` | `archive`, `prefix`, `replace?` | `bytes`, after `base.progress {done,total}` events |
| `base.check` | `prefix?` | `ok`, `problems:[…]` |
| `signin.start` | | `code`, `url`, `expires_at`; then one `signin.state` event |
| `signin.cancel`, `signin.out` | | |
| `signin.status` | | `signed_in`, `plan?`, `email?` |
| `provider.list` | | `providers:[{id,name,note,kind,key_url?,base_url?,ready,active}]`, `current` |
| `provider.use` | `provider`, `model?` | `model` as in `hello`; for a provider that is `ready` |
| `key.check` | `provider`, `key`, `base_url?` | `ok`, `checked`, `models:[id…]`, `list:[{id,name,reasoning:[…]}]`; nothing is saved |
| `key.save` | `provider`, `key`, `base_url?`, `model?` | `model` as in `hello` |
| `model.list` | | `models:[{id,name,reasoning:[…]}]`, `current`, `reasoning`. An empty `reasoning` means it can't be chosen for this service. `off` with ChatGPT leaves the choice to the model |
| `model.set` | `model?`, `reasoning?` | `model`. A new model that doesn't know the current reasoning level gets its own default one |

- `base.unpack` takes a Termux bootstrap zip (with its `SYMLINKS.txt`). It unpacks beside `prefix` and swaps the folder in at the end, so a killed unpack never leaves half a base. It runs before anything else exists, so `chelus` itself has to sit with the app's native libraries. A healthy base is only replaced with `replace:true`. These two methods work before `hello`.
- `signin.state {state,plan?,email?,model?,error?}` ends as `done`, `failed`, `expired` or `cancelled`. `done` also switches the model provider to ChatGPT.
- `provider.list` is the provider screen, in the order to show it. Draw it from the answer rather than from a list of your own: a newer Chelus may know more of them. `kind` says what a tap leads to: `key` asks for a key (`key_url` is where a person gets one), `signin` starts `signin.start`, and `address` asks for a `base_url`, a key and a model. `ready` means that its key or sign-in is saved, so `provider.use` can go back to it without asking again. `current` is the `active` one's id, or `local` for a local model server.
- Setting up a `key` provider: `key.check {provider,key}`, let the person pick from `list` (it can hold hundreds of models, so give it a search field, and let them type a name that isn't in it), then `key.save {provider,key,model}`, then `model.set {reasoning}` if they picked a level. Without `model` it starts with the provider's usual one. A key is kept for each provider, so changing over doesn't lose the others.
- `provider` is an `id` with `kind:"key"`, or `custom` with a `base_url`. `openai` with another service's `base_url` still works as it did. `key.check` with `checked:false` means the service gave no way to test the key for free. A `base_url` must be `https`, except on the phone itself or a private network.
- `model` in `hello`, `state` and these answers is `{provider,provider_name,model,reasoning,ready,problem?}`; show `provider_name`.
- `reasoning` is `off`, `low`, `medium`, `high`, `xhigh`, `max` or `ultra`. Each model lists the ones it takes; a list without `off` means it always thinks, and an empty one that it has no such setting or that Chelus knows of none. Another level than those is taken as the nearest one. A change counts from the next turn.
- Keys go in and never come back out: no answer, event or log line holds one.

## Memory, notes and skills

| Method | Params | Result |
| --- | --- | --- |
| `memory.list` | | `memory` and `user`, each `{used,limit,entries:[{id,text}]}` |
| `memory.add` | `target` (`memory` or `user`), `text` | the new list |
| `memory.edit` | `target`, `id`, `text` | the new list |
| `memory.delete` | `target`, `id` | the new list |
| `note.list` | `query?`, `limit?` | `notes:[{name,updated,snippet?}]`, `total` |
| `note.read` | `name` | `name`, `text`, `rev` |
| `note.save` | `name`, `text`, `rev?` | `name`, `rev`; no `rev` creates a new note |
| `note.delete` | `name` | moved to the notes' `.trash` |
| `skill.list` | | `skills:[{name,category,description,pinned}]` |
| `skill.read` | `name` | `name`, `text`, `files:[…]` |
| `skill.save` | `name`, `text` | creates or replaces its `SKILL.md` |
| `skill.delete` | `name` | archived; `skill.undo` brings it back |
| `skill.undo` | `name` | `message` |
| `change.list` | | `changes:[{id,about,title,detail,at}]`, suggested by the background review |
| `change.answer` | `id`, `accept` | `message` |

An id or `rev` that no longer matches gets `changed`: list or read again first.

## The device

`device.wake`, sent when the app comes back to the front and when the network changes. Connections kept from before are dropped, and a wait for a lost connection ends now instead of at `retry_at`. A wait that the service asked for goes on. A kept connection that turns out to be dead never leads to `turn.waiting`: Chelus opens a new one and carries on.

`device.battery {"percent":81,"charging":false,"temperature":29.5}`, sent when it changes. Chelus's battery tool answers from it, so no Termux add-on is needed.

## Errors

Every error is `{"type":"…","message":"…"}`. `message` is a plain sentence that can be shown. `detail`, when it is there, holds the technical cause. Choose the screen by `type`:

| Type | What happened |
| --- | --- |
| `offline` | No connection, or the service's address can't be reached |
| `timeout` | It was reached, but took too long |
| `signed_out` | No sign-in or key yet, or the sign-in ran out |
| `key_rejected` | The service said no to the key |
| `no_credit` | The account is out of balance |
| `rate_limited` | Too many requests; `retry_at` says when to try again, if known |
| `provider_down` | The service has a problem of its own |
| `provider_refused` | The service rejected this request, for example an unknown model |
| `phone_full` | No space left; `needed` and `free` when known |
| `base_damaged` | The Linux base is missing or broken |
| `busy` | That conversation, a job, the package manager or another app process is already working |
| `already_answered`, `expired` | About an approval |
| `changed`, `plan_changed` | It isn't what you last saw |
| `not_found`, `bad_request`, `unsupported` | The request itself |
| `failed` | The work itself failed: a job, or the package manager |
| `stopped` | It was stopped |
| `bad_settings` | `config.toml` can't be read; `message` names the line |
| `internal` | A bug in Chelus |
