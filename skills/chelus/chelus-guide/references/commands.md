# Commands the owner can type

In a terminal. In the Android app that is the Terminal page.

| To | Type |
|---|---|
| See how everything stands | `chelus status` |
| Go through setup again | `chelus setup`, or one part: `provider`, `telegram`, `web`, `features`, `skills`, `env` |
| Sign in with ChatGPT | `chelus login`; `--status` and `--logout` do what they say |
| Change model or reasoning | `chelus model`, `chelus reasoning` |
| Chat, or ask once | `chelus`, `chelus chat --new`, `chelus ask "question"` |
| Read old conversations | `chelus sessions`, `chelus show ID` |
| See tokens used | `chelus usage` |
| See or change a setting | `chelus config list`, `chelus config set KEY VALUE`, `chelus config unset KEY` |
| Keep a key for a service | `chelus env set NAME` (asks for the value and hides it), `chelus env list` shows names only |
| See or forget memory | `chelus memory`, `chelus memory forget ...` |
| See notes, find broken links | `chelus notes`, `chelus notes NAME`, `chelus notes --check` |
| Look after skills | `chelus skills`, then `view`, `pending`, `approve ID`, `reject ID`, `undo NAME`, `pin NAME`, `history`, `install-starters` |
| Look after jobs | `chelus cron`, then `add`, `pause`, `resume`, `remove`, `run`, `runs` |
| Stop a background command | `chelus jobs`, `chelus jobs kill ID` |
| Take back an "Always" | `chelus approvals`, `chelus approvals revoke ID` |
| Change the voice | `chelus persona path` says which file to write |
| Run the Telegram bridge | `chelus telegram`; guests with `chelus telegram guests add ID` |

Inside a terminal chat: `/status`, `/model`, `/reasoning`, `/new`, `/skills`, `/pending`,
`/undo NAME`, `/learn`, `/memory`, `/notes`, `/cron`, `/approvals`, `/help`, `/quit`.

`/learn` turns what was just done, or a topic after it, into a skill.

`chelus COMMAND --help` settles any doubt about options.
