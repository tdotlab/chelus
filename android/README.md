# Chelus for Android

The Chelus app: one app, one agent. Chat is home, with Chelus's avatar above it; a sidebar opens the
terminal, the home folder's files, memory, notes, skills, jobs and past conversations. Plain Android
views in Java, no outside libraries, so nearly all of the download is the small Linux system it
carries.

**Where it stands:** the app runs Chelus itself. `chelus app` ships inside the APK and talks to the
screen over a pipe ([`docs/APP_PROTOCOL.md`](../docs/APP_PROTOCOL.md)), so chat, approvals, stop,
history and search are real. You connect a model in the app: an API key for any of the services Chelus
knows (OpenRouter, Anthropic, OpenAI, Google and more), another service by its address, or a ChatGPT
sign-in. The app draws that list from what Chelus tells it, so a new service needs no change here. The
terminal and Files share the same home folder and programs as chat. What has run on a real phone is
in [`docs/STATUS.md`](../docs/STATUS.md).

While another app is in front, notifications say when Chelus needs an OK, has answered or has something
from a scheduled job. Jobs wake the phone, also when the app is closed. A risky step can be turned down
from its notification, but is only allowed in the app, with the whole command on screen.

Not built: editing or deleting memory, notes and skills from their pages, loading more than the last 100 turns of a conversation, a lasting
signing key, and upgrading the packages of the Linux base when the app updates.

## Get a test build

Every push that touches `android/` or the Rust source builds one. On GitHub, open **Actions**, then **Android app**,
then the newest run with a green check. Under **Artifacts**, `chelus-test-N-arm64.apk` is the app for
nearly every phone of the last years, and `-arm32.apk` for small ones that still run 32-bit Android,
like the Galaxy A10e (`-x64.apk` is for emulators). You have to be signed in to GitHub to download it.

Test builds are signed with a throwaway key that lives only in the build cache, so a newer one
normally installs over an older one. If Android refuses with a "conflict" message, the cache was
cleared: remove the old app first. A lasting key has not been made yet.

## Build it yourself

With JDK 17, the Android SDK (platform 36) and NDK, and Rust:

```sh
cd android
rustup target add aarch64-linux-android
base/build-chelus.sh arm64                                # Chelus itself
python3 base/build-base.py aarch64 app/src/arm64/assets   # the Linux base; needs dpkg-deb
./gradlew testArm64ReleaseUnitTest assembleArm64Release
```

For 32-bit phones use `arm32`, `armv7-linux-androideabi` and `arm`. The APK lands in
`app/build/outputs/apk/arm64/release/`, signed with your machine's debug key. It refuses to package
without Chelus. Without the base it still builds, and the terminal runs Android's own bare shell.

To also run the tests that drive a real Chelus, build one for your machine (`cargo build`) and set
`CHELUS_BIN` to it. Without that they are skipped.

## Code map (`app/src/main/java/com/chelus/`)

- `link/`: everything that talks to Chelus, with no Android in it, so it's tested on a plain JVM.
  `Link` is the pipe and `ProcessLink` the real one, to `chelus app`; `Chelus` is the requests and
  events, `Conversation` what a chat looks like on screen, `Services` who can run the model and `Models`
  what they offer. Tests use `StandIn`, a scripted other end.
- `ui/`: colors and type (`Look`), the avatar (`AvatarState` decides, `Avatar` draws), the head that
  looks over the approval panel (`Peek`), Markdown (`Markdown`, `Prose`).
- `MainActivity` is the only screen. `Header` stays put while chat and terminal trade places.
  `Transcript`, `AskPanel` and `Composer` (with the model and its reasoning) are the chat; `Drawer` is the sidebar; `Shelf` holds the
  pages it opens (`Files`, `ModelPages` for keys, signing in and picking a model, and `Library` for memory,
  notes, skills and jobs, `Storage` for what it all takes up and for adding programs); `Inside` is the page behind the avatar; `Sheet` is the menus.
- `App` starts Chelus once the Linux base is unpacked, and tells it when the network changes. `Keep` is the foreground service that holds
  the phone awake while Chelus works, `Wake` the alarm for the next job, and `Notices` the notifications.
- `term/`: `Base` unpacks the Linux system once, `Shell` is the one shell behind the terminal, and
  `Above` prints Chelus's commands above its prompt. `TerminalPane` is what you see of it.
- `../terminal/` (module): Termux's terminal engine and view. Its README lists what was changed.
- `../base/`: `build-base.py` makes the Linux system from Termux's prebuilt packages. `files/` is what
  Chelus adds, above all `retarget`, which renames each package that `apt` installs later. An app
  update replaces those few files in a system that is already unpacked, and nothing else in it.
  `build-chelus.sh` cross-compiles Chelus to `jniLibs/<abi>/libchelus.so`: Android only unpacks and
  runs files named like libraries.
- `ci/walk.py` taps through the app on an emulator, with a pretend model, and fails on a crash.
  `ci/tools.py` runs the ARM builds of the Linux system on ARM machines, as the emulators are x86.

## The avatar

Videos are in `app/src/main/assets/avatar/`, named for the state they show: square H.264, 480 px,
five seconds, on black. They play muted and looped (`milestone_level_up` once), cut to the circle from
the middle of the frame, and stop while something covers them. With Android's animations turned off
only the first frame shows. A still of the same turtle lies under them, and shows until the first
frame, and whenever no video can play. These are the only binary files besides the font.

| File | When | Without it |
| --- | --- | --- |
| `idle.mp4` | nothing is going on, or Chelus is waiting for an OK | the still |
| `working.mp4` | a turn or a job is under way | `idle` |
| `connecting.mp4` | no answer from Chelus yet, or it is retrying the model | `idle` |
| `making_something.mp4` | writing a file, a note or a skill | `working` |
| `waiting_for_subagents.mp4` | never: Chelus has no subagents, and there is no such video yet | `working` |
| `milestone_level_up.mp4` | never: nothing calls `Avatar.play` yet | skipped |

When several apply, `connecting` comes first, then a one-time state, then the order from
`waiting_for_subagents` up to `working`. A state stays at least 0.7 s so quick tools don't make it
flicker; `connecting` doesn't wait. A new state is a line in `AvatarState.Mood` and a rule for when.

The still is `app/src/main/assets/chelus_face.b64`, a webp written as text so that it can be pushed
with tools that only carry text. `Face` decodes it; the sidebar shows only the head.

## Things that must stay as they are

- **`com.chelus` is exactly 10 characters**, like `com.termux`. Termux's prebuilt programs have that
  name inside them, and a name of the same length can be swapped in without moving a byte.
- **`targetSdk` stays 28.** From 29 on, Android refuses to run programs from an app's own folder,
  which is what the terminal is for. The price is no Play Store, and a warning about an older app
  when installing.
- **One look.** Menus and dialogs are the app's own (`Sheet`), in the colors of `Look`. Nothing from
  Termux's own screens comes in.

## License

MIT, like the rest of this repository. The title font, Libre Caslon Display, is under the SIL Open
Font License (`app/src/main/assets/caslon-license.txt`). The terminal engine in `terminal/` comes from
[termux-app](https://github.com/termux/termux-app) and is Apache 2.0 (`terminal/LICENSE`); none of
Termux's GPL app code is used.

The programs in the Linux system are separate works under their own licenses, many of them GPL. They
are Termux's builds with one name changed. Their license texts are on the phone under
`$PREFIX/share/doc` and `$PREFIX/share/LICENSES`, and their sources and build recipes are at
[termux-packages](https://github.com/termux/termux-packages).
