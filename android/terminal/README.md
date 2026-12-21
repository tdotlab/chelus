# Terminal engine

`terminal-emulator` and `terminal-view` from [termux-app](https://github.com/termux/termux-app) at
commit `e61a5bec9cb0a4b69476c35d08381a3ab94c6c4d` (2026-12-20), put together as one library. They
come from Android-Terminal-Emulator by Jack Palevich and others, and are under the Apache License
2.0 (`LICENSE`), an exception from the GPLv3 that covers the rest of termux-app. No GPLv3 code from
termux-app is here.

Changed for Chelus:

- The third choice when text is selected is "Ask Chelus" and calls `TerminalViewClient.onAskAbout`,
  in place of "More" and its context menu.
- The selection handles are off-white.
- One build file for both parts. The native library supports 16 KB pages.
