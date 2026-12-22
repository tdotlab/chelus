# On Android

Chelus runs as an ordinary app here, inside Termux or inside its own app. It has its own
Linux folder and packages. It can't see into other apps.

## What works without any extra rights

| To | Command |
|---|---|
| Model, Android version, chip | `getprop ro.product.model`, `ro.build.version.release`, `ro.product.cpu.abi` |
| Open a web page or a file's app | `am start -a android.intent.action.VIEW -d URL` |
| Open a settings page | `am start -a android.settings.SETTINGS` |
| Look for an installed app | `pm list packages`, filtered by part of the package name |

Opening something works only while the terminal or the app is on the screen; from the
background, Android 10 and later quietly refuse.

`pm list packages` lists package names, not the names under the icons, and newer Android
versions show only part of them. "No match" means "not visible from here".

## With Termux's API add-on

In Termux, `termux-notification`, `termux-clipboard-get`, `termux-tts-speak`,
`termux-location` and their relatives need two things: the `termux-api` package and the
Termux:API app from the same source as Termux. If a command hangs, the app is missing. The
Chelus app doesn't have these commands.

## Shared storage

In Termux, `termux-setup-storage` makes `~/storage` after the owner agrees. Files under
`/sdcard` can't be marked executable; keep scripts in the home folder.

## Seeing the screen, tapping, reading other apps

Not possible for an ordinary app. The one way without root is adb, with the owner's help:

1. `pkg install android-tools`.
2. The owner turns on Developer options, then Wireless debugging (Android 11 or later).
3. "Pair device with pairing code" shows an address and a code:
   `adb pair 127.0.0.1:PAIRING_PORT CODE`.
4. The main Wireless debugging page shows a second, different port:
   `adb connect 127.0.0.1:PORT`. Then `adb devices` lists it.
5. `adb -s 127.0.0.1:PORT shell` runs as Android's shell user, who may take screenshots
   (`screencap`), tap (`input`) and read system state (`dumpsys`).

The connect port changes each time Wireless debugging is switched on, and only the owner
can read it off the screen. This opens far more than Chelus normally has: explain that,
and get a clear yes before pairing.
