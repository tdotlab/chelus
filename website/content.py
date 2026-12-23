"""Human-readable site copy. Setup stays aligned with the repository README."""
from html import escape


REPO = 'https://github.com/tdotlab/chelus'


def code(text: str, language: str = 'sh') -> str:
    return f'<div class="code-block"><span class="code-language">{language}</span><button type="button" class="copy-button" aria-label="Copy code" data-copy hidden><img src="{{{{base}}}}assets/icons/copy.svg" alt="" width="18" height="18"></button><pre><code>{escape(text.strip())}</code></pre><span class="copy-status" role="status" aria-live="polite"></span></div>'


def page(title, heading, intro, body, kicker='THE CHELUS GUIDE'):
    return dict(title=title, description=intro, heading=heading, intro=intro, body=body, kicker=kicker)


PAGES = {
    'start': page('Get started', 'A small beginning.', 'Install Chelus in Termux or on Linux, connect a model, and have your first conversation.', r'''
<h2 id="requirements">What you’ll need</h2>
<ul><li><a href="https://termux.dev/">Termux</a> on Android, or a Linux machine.</li><li>An API key from OpenRouter, Anthropic, OpenAI, Google Gemini, xAI, DeepSeek, Mistral, Groq, Moonshot AI or Z.ai, a ChatGPT plan, or any other OpenAI-compatible API. Inference is remote and your provider’s terms and prices apply.</li><li>Time for one compile. There are no prebuilt releases yet.</li></ul>
<p>Other devices have their own pages: a <a href="{{base}}guide/kindle/">jailbroken Kindle</a>, or the <a href="{{base}}guide/android-app/">Android app</a>.</p>
<h2 id="install">Install</h2>
<p>The install script adds missing build tools (Termux and Debian/Ubuntu), builds from <code>main</code>, installs <code>chelus</code>, and starts setup on a fresh install:</p>
''' + code('curl -fsSL https://raw.githubusercontent.com/tdotlab/chelus/main/install.sh | bash') + r'''
<p>Prefer to read before you run? So you should. With Rust and a C compiler already installed, the same thing by hand:</p>
''' + code('git clone https://github.com/tdotlab/chelus.git ~/chelus\ncd ~/chelus\ncargo build --release --locked\nmkdir -p ~/.local/bin\ninstall -m 755 target/release/chelus ~/.local/bin/chelus   # $PREFIX/bin/chelus on Termux') + r'''
<h2 id="connect">Connect a model</h2>
<p>Running <code>chelus</code> for the first time walks you through it; <code>chelus setup</code> reopens the menu.</p>
<p><strong>ChatGPT, no API key.</strong> This prints a web address and a short code. Open the address on any device, enter the code, and you’re signed in.</p>
''' + code('chelus login') + r'''
<p><strong>An API key.</strong> Setup lists ten services by name: OpenRouter (hundreds of models with one key), Anthropic, OpenAI, Google Gemini, xAI, DeepSeek, Mistral, Groq, Moonshot AI and Z.ai. It asks for the key with hidden input, stores it in a file only you can read, and lets you pick from the service’s own list of models. Each service keeps its own key, so you can switch back without typing it again.</p>
''' + code('chelus setup provider\nchelus model              # change the model later') + r'''
<p>All but DeepSeek were added on 2026-12-23 and have been tested against stand-in servers, not yet with a live key.</p>
<p><strong>Anything else that speaks the OpenAI way,</strong> such as your own <code>llama-server</code>, goes under “Another OpenAI-compatible service” in setup, or in <code>config.toml</code>:</p>
''' + code('provider = "custom"\nbase_url = "https://example.com/v1"\nmodel = "name-of-the-model"\n# its key, if it wants one, goes in ~/.config/chelus/custom.key', 'toml') + r'''
<p>Never put a key in a project file, a chat message or a commit.</p>
<h2 id="first-conversation">Start a conversation</h2>
''' + code('chelus\nchelus ask "What can you tell me about this device?"\nchelus status') + r'''
<p>Try “Remember that I keep my projects in ~/projects.” Then type <code>/new</code> and ask where your projects are. Memory carries across conversations.</p>
<h2 id="next">Make it useful</h2>
<div class="next-links"><a href="{{base}}guide/telegram/">Connect Telegram <span>Reach the device from a private chat.</span></a><a href="{{base}}guide/notes/">Start a notes folder <span>Linked Markdown notes the agent searches and keeps up to date.</span></a><a href="{{base}}guide/memory-and-skills/">Teach it your workflow <span>Keep context and turn procedures into readable skills.</span></a><a href="{{base}}guide/tools-and-approvals/">Understand approvals <span>See what Chelus can run, and what needs your say-so.</span></a></div>
<h2 id="troubleshooting">If something gets stuck</h2>
<p><code>chelus status</code> shows the provider, sign-in and channels. If <code>chelus</code> isn’t found, check that the folder you installed it in is on your <code>PATH</code>. Exit code <code>2</code> is a configuration problem, <code>1</code> a model or API failure. TLS errors usually mean the device’s date and time are wrong.</p>
''', 'GET STARTED'),
    'guide': page('Guide', 'Make it your own.', 'Start with a conversation. Add the pieces that make Chelus useful where you put it.', r'''
<h2 id="devices">Pick your device</h2>
<div class="guide-links"><a href="{{base}}start/"><span class="eyebrow">TERMUX &amp; LINUX</span><h3>Get started</h3><p>Build it, sign in, talk to it.</p></a><a href="{{base}}guide/kindle/"><span class="eyebrow">E-READER</span><h3>Jailbroken Kindle</h3><p>Cross-build a static binary, copy it over, keep your sign-in across restarts.</p></a><a href="{{base}}guide/android-app/"><span class="eyebrow">ANDROID, NO TERMUX</span><h3>The Android app</h3><p>Chat, avatar and a real terminal in one APK. Young.</p></a></div>
<h2 id="first-steps">Then add what you need</h2>
<div class="guide-links"><a href="{{base}}guide/telegram/"><span class="eyebrow">01 / STAY IN TOUCH</span><h3>Telegram</h3><p>Your private bot, separate guest conversations, and keeping the bridge up.</p></a><a href="{{base}}guide/memory-and-skills/"><span class="eyebrow">02 / KEEP THE CONTEXT</span><h3>Memory &amp; skills</h3><p>Remember useful facts and save procedures you can inspect, revise and undo.</p></a><a href="{{base}}guide/notes/"><span class="eyebrow">03 / WRITE IT DOWN</span><h3>Notes</h3><p>A folder of linked Markdown notes the agent searches, files into and keeps tidy.</p></a><a href="{{base}}guide/tools-and-approvals/"><span class="eyebrow">04 / DO THE WORK</span><h3>Tools &amp; approvals</h3><p>Search, edit, fetch and run commands behind an explicit approval.</p></a><a href="{{base}}guide/scheduling/"><span class="eyebrow">05 / COME BACK TO IT</span><h3>Scheduled jobs</h3><p>Run prompts or scripts on a schedule while the Telegram bridge is up.</p></a></div>
<h2 id="mental-model">What runs where</h2>
<p>The agent loop, tools, history, memory, notes, skills and Telegram bridge run on your device. The model does not: each turn sends context to the provider you chose. Local storage does not mean your prompts stay on the device. The exception is the experimental <a href="https://github.com/tdotlab/chelus/blob/main/docs/LOCAL.md">local profile</a>, which runs a tiny model on the device itself.</p>
<h2 id="terminal">A few terminal essentials</h2>
''' + code('chelus                    # resume the latest conversation\nchelus chat --new         # start fresh\nchelus sessions           # list conversations\nchelus show 3             # read one\nchelus usage              # token and cache-hit totals\nchelus notes              # recent notes and broken links') + r'''
<p>In chat, <code>/help</code> lists the commands, <code>/quit</code> leaves, and Ctrl-C cancels a reply. The <a href="{{base}}reference/">reference</a> has commands, defaults, file locations and limits.</p>
'''),
    'guide/kindle': page('Jailbroken Kindle', 'An agent\nin an e-reader.', 'A Kindle has no compiler, no Python and no app store for this. A static binary doesn’t care.', r'''
<div class="callout"><strong>What has actually happened.</strong><p>On a jailbroken 10th-generation Kindle Basic, the ordinary ARMv7 static build signed in to ChatGPT with the device code and answered a real prompt on the device (<code>gpt-6-luna</code>, 2026-12-22). Surviving a reboot, running tools, Telegram and long sessions have not been tested there.</p></div>
<h2 id="requirements">What you’ll need</h2>
<ul><li>A Kindle you have already jailbroken, with SSH access. Jailbreaking is at your own risk and isn’t covered here.</li><li>A computer with <a href="https://rustup.rs/">Rust</a> and <a href="https://ziglang.org/download/">Zig</a>.</li><li>A ChatGPT account or an API key.</li></ul>
<h2 id="build">Build on your computer</h2>
''' + code('git clone https://github.com/tdotlab/chelus.git\ncd chelus\nrustup target add armv7-unknown-linux-musleabihf\ncargo install cargo-zigbuild --locked\ncargo zigbuild --release --locked --target armv7-unknown-linux-musleabihf') + r'''
<p>The result is a single file of about 5 MB with SQLite and TLS root certificates inside. Use Zig as shown: a build made with plain <code>musl-gcc</code> crashed in our tests.</p>
<h2 id="copy">Copy it over</h2>
<p>Here <code>kindle</code> is your SSH alias for the device.</p>
''' + code('ssh kindle \'mkdir -p /var/local/chelus-home\'\nssh kindle \'cat > /var/local/chelus && chmod 755 /var/local/chelus\' \\\n  < target/armv7-unknown-linux-musleabihf/release/chelus') + r'''
<h2 id="home">Keep your sign-in</h2>
<p>Root’s home on a Kindle is under <code>/tmp</code>, which lives in RAM. Left alone, your sign-in, settings and history disappear at the next reboot. A two-line wrapper gives Chelus a home that stays:</p>
''' + code('ssh kindle \'cat > /var/local/chelus-run && chmod 755 /var/local/chelus-run\' <<\'EOF\'\n#!/bin/sh\nHOME=/var/local/chelus-home exec /var/local/chelus "$@"\nEOF') + r'''
<h2 id="run">Sign in and talk</h2>
''' + code('ssh -t kindle /var/local/chelus-run login\nssh -t kindle /var/local/chelus-run\nssh kindle \'/var/local/chelus-run ask "What is 17 x 24 + 6?"\'') + r'''
<p>The sign-in shows a web address and code; approve it on your phone or computer.</p>
<h2 id="limits">Know the limits</h2>
<ul><li>A Kindle shell over SSH is usually root. Read each command before you approve it.</li><li>The battery tool now reads what Linux reports about a battery. That hasn’t been tried on a Kindle.</li><li>The Kindle sleeps to save power, and SSH goes with it.</li><li>Showing the conversation on the e-ink screen is not something Chelus does itself.</li></ul>
''', 'DEVICES'),
    'guide/android-app': page('Android app', 'One APK.\nNothing else.', 'Chat, an avatar and a real terminal, with Chelus and a trimmed Termux inside. Real, and young.', r'''
<h2 id="what">What it is</h2>
<p>Chat is the home screen with Chelus’s avatar above it. A sidebar opens the terminal, your home folder’s files, memory, notes, skills, jobs and past conversations. The app runs the same Chelus binary as everywhere else and talks to it over a pipe, not a network port. Chat and terminal share one home folder and one set of programs. Inside the app, paste an API key for OpenRouter, Anthropic, OpenAI, Google Gemini or any of the other services Chelus knows, or sign in to ChatGPT.</p>
<p>It needs Android 8 or newer. It is built for 64-bit ARM, and for 32-bit phones such as the Galaxy A10e.</p>
<h2 id="status">Where it stands</h2>
<div class="callout"><strong>Treat it as a first flight.</strong><p>The project’s owner has used test build 0.1.3, with the real Chelus inside, on a phone. Later builds, with the full list of services, pass a long automatic walk on emulated Android 11 and 15 phones against a pretend model. They are not yet confirmed on a phone, and no live API key has been tried in them.</p></div>
<p>Scheduled jobs wake the phone, also when the app is closed, and notifications say when Chelus needs an OK, has answered or has a job’s result. This has run on emulated phones, one of them in Android’s deep sleep, and not on a real one yet. A phone maker’s battery saver can still make jobs late.</p>
<p>Not built yet: editing memory, notes and skills from their pages, loading more than the last 100 turns, upgrading the Linux system when the app updates, and a permanent signing key. Android 12 and later may kill long terminal jobs.</p>
<h2 id="get">Get a test build</h2>
<p>Open the <a href="https://github.com/tdotlab/chelus/actions/workflows/android.yml">Android app workflow</a>, pick the newest successful run, and download <code>arm64</code> (nearly every recent phone, about 31 MB) or <code>arm32</code> (about 26 MB) under Artifacts. You need to be signed in to GitHub.</p>
<p>Test builds are signed with a throwaway key. If Android reports a conflict when you update, you have to remove the old app first, which deletes its data. Don’t keep anything in it that you can’t lose. It targets an older Android API on purpose, so that its own programs can run, and Android will warn you about that when installing.</p>
<p>To build it yourself, see <a href="https://github.com/tdotlab/chelus/blob/main/android/README.md">android/README.md</a>. The protocol between app and agent is in <a href="https://github.com/tdotlab/chelus/blob/main/docs/APP_PROTOCOL.md">docs/APP_PROTOCOL.md</a>.</p>
''', 'DEVICES'),
    'guide/telegram': page('Telegram', 'The device stays home.\nThe conversation doesn’t.', 'A private chat with the agent wherever it runs. The bridge polls Telegram over HTTPS, so there is no public IP or open port to set up.', r'''
<h2 id="create-bot">Create your bot</h2>
<p>In Telegram, use <a href="https://t.me/BotFather">BotFather</a> to create a bot and keep its token private. You’ll also need your numeric Telegram user ID (for example from <code>@userinfobot</code>), which is how Chelus recognises the owner.</p>
<h2 id="start-bridge">Set up and start</h2>
''' + code('chelus telegram') + r'''
<p>The first time, it asks for the token and your ID, saves them with owner-only permissions, and starts the bridge. <code>chelus setup telegram</code> changes them later. The bridge has to stay running to answer messages and run scheduled jobs.</p>
<h2 id="keep-running">Keep it running</h2>
''' + code('mkdir -p ~/.local/share/chelus\n(nohup setsid chelus telegram > ~/.local/share/chelus/telegram.log 2>&1 < /dev/null &)') + r'''
<p>On Android, to start it after a reboot, install Termux:Boot from the same source as Termux, open it once, then from a checkout of the repository:</p>
''' + code('mkdir -p ~/.termux/boot\ncp ~/chelus/scripts/termux-boot-chelus.sh ~/.termux/boot/start-chelus\nchmod 700 ~/.termux/boot/start-chelus') + r'''
<div class="callout"><strong>Android can still stop Termux.</strong><p>Exclude it from battery optimisation, and don’t treat a phone as a guaranteed notification service. Days of unattended running have not been logged.</p></div>
<h2 id="commands">Chat commands</h2>
<div class="table-scroll"><table><thead><tr><th scope="col">Command</th><th scope="col">Use it to</th></tr></thead><tbody><tr><td><code>/new</code></td><td>Start a fresh conversation.</td></tr><tr><td><code>/stop</code></td><td>Cancel the retry countdown while the model is down.</td></tr><tr><td><code>/memory</code></td><td>Inspect owner memory.</td></tr><tr><td><code>/notes</code>, <code>/note NAME</code></td><td>Recent notes and broken links, or one note.</td></tr><tr><td><code>/learn [what]</code></td><td>Turn a procedure into a skill.</td></tr><tr><td><code>/skills</code>, <code>/pending</code>, <code>/undo NAME</code></td><td>Skills, changes waiting for your OK, and undo.</td></tr><tr><td><code>/approvals</code></td><td>Inspect or revoke tool grants.</td></tr><tr><td><code>/cron</code></td><td>Manage scheduled jobs without the model.</td></tr><tr><td><code>/stats</code></td><td>Toggle the memory, CPU and battery footer.</td></tr><tr><td><code>/help</code></td><td>List the commands.</td></tr></tbody></table></div>
<p>You can send a photo; a model that accepts images will see it.</p>
<h2 id="guests">Guests stay separate</h2>
''' + code('chelus telegram guests add USER_ID\nchelus telegram guests list\nchelus telegram guests remove USER_ID') + r'''
<p>Guests have their own conversations, stay inside the work folder, cannot read memory, notes or skills, and cannot run risky tools. Their requests are billed to your model account. Restart the bridge after changing the list.</p>
'''),
    'guide/memory-and-skills': page('Memory & skills', 'Keep the useful parts.', 'Memory keeps facts. Skills keep procedures. Both are plain files on your device that you can inspect and manage.', r'''
<h2 id="memory">Facts across conversations</h2>
<p>Tell Chelus something worth keeping. It saves it and says what it saved. Edits and removals proposed by the background review wait for your approval.</p>
''' + code('chelus memory\nchelus memory forget user 2') + r'''
<p>List first, so you forget the right entry. Memory is deliberately small, because it goes into every prompt: people, projects, places and lists belong in <a href="{{base}}guide/notes/">notes</a>. Chelus can also search your past conversations.</p>
<h2 id="skills">Workflows as skills</h2>
<p>A skill is a readable <code>SKILL.md</code> procedure, optionally with reference files or scripts. Teach one from instructions, files or what you just did:</p>
''' + code('/learn how we prepare a release checklist', 'chat') + r'''
<p>Saving a skill asks for approval by default. Sixteen starter skills are built into the binary and installed on first run, from finding out what a device can do and keeping programs running to taking notes, searching the web and systematic debugging. Ones you edit or delete stay that way.</p>
<h2 id="manage">Inspect, approve, undo</h2>
''' + code('chelus skills\nchelus skills pending\nchelus skills view NAME\nchelus skills history NAME\nchelus skills undo NAME\nchelus skills pin NAME\nchelus skills install-starters   # put starters back') + r'''
<p>Pinned skills are left alone by automatic curation, which archives unused skills that background review created.</p>
<h2 id="control">What gets sent</h2>
<p>Memory, notes and skills can all end up in the context sent to your model provider, so keep secrets out of them. Guests can reach none of the three.</p>
'''),
    'guide/notes': page('Notes', 'Write it down.\nFind it again.', 'A folder of linked Markdown notes for everything too long for memory: people, projects, places, lists and decisions.', r'''
<h2 id="format">Plain files you can open anywhere</h2>
<p>Notes are ordinary <code>.md</code> files with <code>[[wikilinks]]</code>, <code>#tags</code> and YAML frontmatter, the format Obsidian, Markor, Logseq and others read. Open the folder in one of them, or point Chelus at a vault you already keep.</p>
<h2 id="ask">Just ask</h2>
<p>Mention something worth keeping, or ask what you know. Chelus searches first, adds to the note on that topic, and creates a note only for a new one.</p>
''' + code('you     Add the Hokusai print to my wish list.\nchelus  Done.\n        added to the end of Lists/Wish list.', 'chat') + r'''
<p>Moving or renaming a note rewrites the links to it, and asks first if more than 20 notes would change. Trashing moves a note into the folder’s <code>.trash</code>; nothing is erased.</p>
<h2 id="review">Filed in the background</h2>
<p>Every ten messages by default, a background review reads the conversation and files what you mentioned in passing. Additions are saved and reported. Edits and rewrites wait under <code>/pending</code> with the diff.</p>
<h2 id="check">Keep the folder tidy</h2>
''' + code('chelus notes\nchelus notes --check\nchelus notes "Dana Okafor"') + r'''
<p>The check lists links that point at nothing, orphaned notes, duplicate names and notes that search can’t read. It changes nothing.</p>
<h2 id="where">Where the notes live</h2>
<p><code>~/.local/share/chelus/notes</code> by default, off limits to the general file tools. The search index is a cache that can be deleted. In a container measurement on x86_64, 2,000 notes indexed in under half a second; a slow phone takes far longer the first time.</p>
<div class="callout"><strong>Shared storage is a trade.</strong><p>Pointing <code>notes_dir</code> at Android shared storage lets you edit and sync the notes with other apps, which can then also read them. Android can leave Termux able to write there but not list folders; toggling the Storage permission off and on fixes it. This setup hasn’t been verified on a phone.</p></div>
<p>Turn notes off with <code>notes = false</code>. The design is in <a href="https://github.com/tdotlab/chelus/blob/main/docs/NOTES.md">docs/NOTES.md</a>.</p>
'''),
    'guide/tools-and-approvals': page('Tools & approvals', 'Useful tools.\nAn explicit say-so.', 'Chelus works with files, web pages and shell commands. Actions that change things ask first.', r'''
<h2 id="tools">What the agent can use</h2>
<div class="table-scroll"><table><thead><tr><th scope="col">Tool</th><th scope="col">What it does</th></tr></thead><tbody><tr><td><code>list_dir</code>, <code>read_file</code>, <code>search_files</code></td><td>Look around and search. No approval.</td></tr><tr><td><code>write_file</code>, <code>edit_file</code></td><td>Write a file or replace text in one. Asks, with a diff for edits.</td></tr><tr><td><code>run_shell</code></td><td>Run a shell command. Asks.</td></tr><tr><td><code>shell_jobs</code></td><td>List background commands, read logs, stop one.</td></tr><tr><td><code>web_fetch</code>, <code>web_search</code></td><td>Read public pages or search the web.</td></tr><tr><td><code>memory</code>, <code>session_search</code></td><td>Keep facts and search past conversations.</td></tr><tr><td><code>notes_search</code>, <code>note_read</code>, <code>note_write</code>, <code>note_edit</code>, <code>note_move</code>, <code>note_trash</code></td><td>The notes folder. Nothing is erased; large moves ask.</td></tr><tr><td><code>skills_list</code>, <code>skill_view</code>, <code>skill_manage</code></td><td>Read and save skills. Saving asks by default.</td></tr><tr><td><code>cron</code></td><td>Scheduled jobs. Changes ask.</td></tr><tr><td><code>battery_status</code></td><td>Battery readings in the Android app, in Termux with Termux:API, and on Linux that reports a battery.</td></tr></tbody></table></div>
<p>The model picks tools; what works depends on the device and what’s installed on it.</p>
<h2 id="approvals">Choose the scope</h2>
<ul><li><strong>Once:</strong> this call only.</li><li><strong>Session:</strong> ordinary risky tools for the rest of this conversation.</li><li><strong>Always:</strong> this exact tool, folder, target and content. A different command asks again.</li></ul>
<p>“Always” is never a command-prefix or allow-everything grant. Unanswered Telegram requests time out after three minutes.</p>
''' + code('chelus approvals\nchelus approvals revoke ID\nchelus approvals clear') + r'''
<h2 id="shell">Shell access is not a sandbox</h2>
<div class="callout"><strong>Approve with the device in mind.</strong><p>An approved command runs with your user’s permissions, which on some devices means root. <code>chelus ask</code> refuses risky tools unless you pass <code>--allow-risky</code>.</p></div>
<p>The file tools refuse Chelus’s own config and data folders and <code>~/.ssh</code>. Telegram guests are confined to the work folder and cannot run risky tools.</p>
<h2 id="background">Slower commands</h2>
<p>A foreground command gets 120 seconds by default. Background commands get up to 30 minutes, three at a time, with a finish notice from the Telegram bridge. They survive a bridge restart, not a reboot.</p>
<h2 id="web">Web access</h2>
<p>Web tools are owner-only and need no approval. Fetching is limited to public HTTP(S) pages: no local networks, cloud metadata addresses or credentials. Search uses DuckDuckGo, or Brave Search if you add a key with <code>chelus setup web</code>.</p>
'''),
    'guide/scheduling': page('Scheduled jobs', 'Give later a place.', 'Schedule a prompt or a script, and get the result in Telegram while the bridge is running.', r'''
<h2 id="create">Create a job</h2>
''' + code('chelus cron add --name tea "in 30m" Remind me the tea is ready\nchelus cron add "every day at 9am" Check the battery and tell me if it is under 30 percent') + r'''
<p><code>in 30m</code> happens once; <code>30m</code> or <code>every 2h</code> repeats. Weekdays (<code>every monday 9am</code>), five-field cron and timestamps work too, in the device’s local time. You can also just ask in chat; the model’s <code>cron</code> tool asks before changing anything.</p>
<h2 id="manage">Inspect, pause, remove</h2>
''' + code('chelus cron\nchelus cron runs\nchelus cron pause JOB\nchelus cron resume JOB\nchelus cron run JOB\nchelus cron remove JOB') + r'''
<p>In Telegram, <code>/cron</code> does the same without the model, so you can stop a noisy job while the provider is down.</p>
<h2 id="permissions">Unattended means nobody can approve</h2>
<p>Each scheduled prompt starts a fresh conversation. Risky tools work only with an existing “Always” grant for that exact action. A reply of <code>[SILENT]</code> sends nothing. A recurring job that was missed catches up once.</p>
<h2 id="scripts">Skip the model when a script will do</h2>
<p>Put a script in <code>~/.local/share/chelus/scripts/</code>. This example assumes you wrote <code>battery.py</code>; it isn’t bundled.</p>
''' + code('chelus cron add --name battery --script battery.py --no-agent "every day at 9am"') + r'''
<p>With <code>--no-agent</code> the script’s output is the message and no tokens are used. Without it, the output becomes context for the prompt. Scripts run with key and token variables removed, a five-minute limit and bounded output.</p>
<h2 id="reliability">The bridge is the clock</h2>
<div class="callout"><strong>No bridge, no jobs.</strong><p>Jobs run only while <code>chelus telegram</code> is running. <a href="{{base}}guide/telegram/#keep-running">Termux:Boot</a> can restart it after a reboot. Multi-day unattended runs have not been logged.</p></div>
'''),
    'reference': page('Reference', 'The details, in reach.', 'Commands, configuration, local storage and the limits worth knowing.', r'''
<h2 id="commands">Commands</h2>
''' + code('chelus                       chat (chelus chat --new | --session 3)\nchelus ask "question"        one reply, then exit\nchelus status                provider, auth, channels (alias: doctor)\nchelus setup [section]       provider, telegram, web, features, skills, env\nchelus login [--status|--import|--logout]\nchelus model | reasoning\nchelus config [list|get|set|unset|path]\nchelus env [list|set|unset|path]\nchelus sessions | show N | usage\nchelus memory | notes [--check|NAME] | skills | persona\nchelus cron | jobs | approvals\nchelus telegram [setup|guests]', 'text') + r'''
<p>Exit codes: <code>0</code> success, <code>1</code> model or API error, <code>2</code> configuration error, <code>130</code> interrupted.</p>
<h2 id="configuration">Configuration</h2>
<p>Settings live in <code>~/.config/chelus/config.toml</code>. Unknown keys and wrong types are errors. <code>chelus config set</code> checks a value and rolls back a bad one.</p>
<h2 id="defaults">Defaults from the source</h2>
<p>Generated from <a href="https://github.com/tdotlab/chelus/blob/main/src/config.rs">src/config.rs</a> when the site builds. A temperature of <code>-1</code> means none is sent. Choosing ChatGPT or the local profile changes several of these.</p>
{{settings}}
<h2 id="files">Where things live</h2>
<div class="table-scroll"><table><thead><tr><th scope="col">Location</th><th scope="col">Contents</th></tr></thead><tbody><tr><td><code>~/.config/chelus/</code></td><td>Keys and sign-in, <code>config.toml</code>, <code>env</code>, <code>persona.md</code>.</td></tr><tr><td><code>~/.local/share/chelus/</code></td><td>Conversations, grants and jobs (SQLite), memory, skills, scripts.</td></tr><tr><td><code>~/.local/share/chelus/notes/</code></td><td>The notes folder, unless <code>notes_dir</code> says otherwise.</td></tr><tr><td><code>~/.cache/chelus/</code></td><td>Long tool output and the notes index. Safe to delete.</td></tr></tbody></table></div>
<p><code>CHELUS_CONFIG_DIR</code>, <code>CHELUS_DATA_DIR</code> and <code>CHELUS_CACHE_DIR</code> move them. A <code>persona.md</code> changes the personality.</p>
<h2 id="platform">Platforms</h2>
<p>Chelus builds for Unix-like systems: Linux and Android. Native Windows is not supported. Static ARMv6, ARMv7, ARM64 and x86_64 builds have been tested in emulators or containers; only the devices on the <a href="{{base}}#devices">front page</a> have run it for real. The frozen <a href="https://github.com/tdotlab/chelus/blob/main/legacy/README.md">Python edition</a> covers places a compiled binary can’t go.</p>
<h2 id="limits">Current limits</h2>
<p>Pre-1.0, with no prebuilt releases. Android can terminate Termux, multi-day unattended operation is unproven, and web search depends on the upstream service. <a href="https://github.com/tdotlab/chelus/blob/main/docs/STATUS.md">Project status</a> separates automated tests from things seen on real devices.</p>
<h2 id="attribution">License &amp; acknowledgments</h2>
<p>MIT licensed. Chelus adapts ideas from <a href="https://github.com/NousResearch/hermes-agent">Hermes Agent</a> and is independent of Nous Research. See <a href="https://github.com/tdotlab/chelus/blob/main/NOTICE">NOTICE</a>.</p>
''', 'REFERENCE'),
}
