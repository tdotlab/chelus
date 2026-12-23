# Chelus for Android

The Chelus app: one app, one agent. Chat is home, with Chelus's avatar above it; a sidebar opens the
terminal, the home folder's files, memory, notes, skills, jobs and past conversations. Plain Android
views in Java, no outside libraries, so nearly all of the download is the small Linux system it
carries.

**Where it stands:** chat works against a **stand-in**. `StandIn.java` plays a few scenes over the
same messages the real `chelus app` will use ([`docs/APP_PROTOCOL.md`](../docs/APP_PROTOCOL.md)). It
can't think, go online or run anything, and the app says so on screen. The Memory, Notes, Skills and
Jobs pages are read-only and, for now, show the stand-in's made-up samples, labelled as such. The
**terminal and Files are real**: bash, `apt` and `pkg` from a trimmed Termux, and the folder they work
in. The first run, storage, running jobs and notifications are not built yet. An early build has been
tried on one phone; the rest is emulators and tests.

## Get a test build

Every push that touches `android/` builds one. On GitHub, open **Actions**, then **Android app**,
then the newest run with a green check. Under **Artifacts**, `chelus-test-N-arm64.apk` is the app for
nearly every phone of the last years, and `-arm32.apk` for small ones that still run 32-bit Android,
like the Galaxy A10e (`-x64.apk` is for emulators). You have to be signed in to GitHub to download it.

Test builds are signed with a throwaway key that lives only in the build cache, so a newer one
normally installs over an older one. If Android refuses with a "conflict" message, the cache was
cleared: remove the old app first. A lasting key has not been made yet.

## Build it yourself

With JDK 17 and the Android SDK (platform 36):

```sh
cd android
python3 base/build-base.py aarch64 app/src/arm64/assets   # needs dpkg-deb
./gradlew testArm64ReleaseUnitTest assembleArm64Release
```

The APK lands in `app/build/outputs/apk/arm64/release/`, signed with your machine's debug key. Without
the first line it still builds, and the terminal runs Android's own bare shell instead.

## Code map (`app/src/main/java/com/chelus/`)

- `link/`: everything that talks to Chelus, with no Android in it, so it's tested on a plain JVM.
  `Link` is the pipe, `Chelus` the requests and events, `Conversation` what a chat looks like on
  screen, `StandIn` the pretend other end.
- `ui/`: colors and type (`Look`), the avatar (`AvatarState` decides, `Avatar` draws), the head that
  looks over the approval panel (`Peek`), Markdown (`Markdown`, `Prose`).
- `MainActivity` is the only screen. `Header` stays put while chat and terminal trade places.
  `Transcript`, `AskPanel` and `Composer` are the chat; `Drawer` is the sidebar; `Shelf` holds the
  pages it opens (`Files`, and `Library` for memory, notes, skills and jobs); `Inside` is the page
  behind the avatar; `Sheet` is the menus.
- `term/`: `Base` unpacks the Linux system once, `Shell` is the one shell behind the terminal, and
  `Above` prints Chelus's commands above its prompt. `TerminalPane` is what you see of it.
- `../terminal/` (module): Termux's terminal engine and view. Its README lists what was changed.
- `../base/`: `build-base.py` makes the Linux system from Termux's prebuilt packages. `files/` is what
  Chelus adds, above all `retarget`, which renames each package that `apt` installs later.
- `ci/walk.py` taps through the app on an emulator, takes pictures and fails on a crash.
  `ci/tools.py` runs the ARM builds of the Linux system on ARM machines, as the emulators are x86.

## The avatar

Videos go in `app/src/main/assets/avatar/`, named for the state they show. There are none yet, so the
avatar is a plain black circle. They play muted and looped (`milestone_level_up` once), cut to the
circle from the middle of the frame, and stop while something covers them. With Android's animations
turned off only the first frame shows.

| File | When | Without it |
| --- | --- | --- |
| `idle.mp4` | nothing is going on, or Chelus is waiting for an OK | black circle |
| `working.mp4` | a turn or a job is under way | `idle` |
| `connecting.mp4` | no answer from Chelus yet, or it is retrying the model | `idle` |
| `making_something.mp4` | writing a file, a note or a skill | `working` |
| `waiting_for_subagents.mp4` | never: Chelus has no subagents | `working` |
| `milestone_level_up.mp4` | never: nothing calls `Avatar.play` yet | skipped |

When several apply, `connecting` comes first, then a one-time state, then the order from
`waiting_for_subagents` up to `working`. A state stays at least 0.7 s so quick tools don't make it
flicker; `connecting` doesn't wait. A new state is a line in `AvatarState.Mood` and a rule for when.

The turtle in the sidebar and behind the avatar is a still. It is kept as text (`assets/chelus_face.b64`, a WebP in
base64), and `ui/Face.java` turns it back into a picture.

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
