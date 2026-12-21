# Chelus for Android

The Chelus app: one app, with chat and a terminal over the same home folder. Plain Android views in
Java, no libraries, so the app itself stays around 0.1 MB.

**Where it stands:** chat works against a **stand-in**. `StandIn.java` plays a few scenes over the
same messages the real `chelus app` will use ([`docs/APP_PROTOCOL.md`](../docs/APP_PROTOCOL.md)). It
can't think, go online or run anything, and the app says so on screen. The terminal, first run,
storage, jobs and notifications are not built yet.

## Get a test build

Every push that touches `android/` builds one. On GitHub, open **Actions**, then **Android app**,
then the newest run with a green check. Under **Artifacts**, `chelus-test-N.apk` is the app. You have
to be signed in to GitHub to download it.

Test builds are signed with a throwaway key that lives only in the build cache, so a newer one
normally installs over an older one. If Android refuses with a "conflict" message, the cache was
cleared: remove the old app first. A lasting key has not been made yet.

## Build it yourself

With JDK 17 and the Android SDK (platform 36):

```sh
cd android
./gradlew testReleaseUnitTest assembleRelease
```

The APK lands in `app/build/outputs/apk/release/`, signed with your machine's debug key.

## Code map (`app/src/main/java/com/chelus/`)

- `link/`: everything that talks to Chelus, with no Android in it, so it's tested on a plain JVM.
  `Link` is the pipe, `Chelus` the requests and events, `Conversation` what a chat looks like on
  screen, `StandIn` the pretend other end.
- `ui/`: colors and type (`Look`), the logo as status light (`Mark`), Markdown (`Markdown`, `Prose`).
- `MainActivity` is the only screen. The header stays put while chat and terminal trade places.
  `Transcript`, `AskPanel`, `Composer`, `Drawer`, `Inside` and `Sheet` are its parts.
- `ci/walk.py` taps through the app on an emulator, takes pictures and fails on a crash.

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
Font License (`app/src/main/assets/caslon-license.txt`). No Termux code is in here so far. If some
comes in with the terminal, its license goes next to it.
