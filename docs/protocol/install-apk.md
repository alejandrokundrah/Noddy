# Installing apps from a PC

A PC can install an Android app (`.apk`) on a paired phone in two ways. The
desktop app picks the first that works.

## Through ADB

When the phone is on the PC's ADB server (a USB cable with USB debugging on, or
wireless debugging that the PC's ADB is connected to), the PC streams the APK
to `cmd package install -S <size>` over ADB. The install doesn't use the
Noddy protocol, and Android installs it without asking on the phone. The core
reports progress and the outcome as `ApkInstall` events.

## Over Noddy

Otherwise, if the phone offers `apk.install` ([capabilities](capabilities.md)),
the PC sends the APK as an ordinary file transfer ([files](files.md)) with
`"install_on_arrival": true`. It goes over whatever link the two devices have:
Wi-Fi, USB or the internet. It needs the `files` permission like any other
file.

The phone saves the file, then opens Android's install screen for it. The
first time, Android asks to allow installs from Noddy. Every time, Android asks
the user to confirm before installing. When Android won't open the screen from
the background, the phone posts a notification that opens it when tapped. The
outcome of the install is not reported back to the PC.

A phone that doesn't offer `apk.install` (an older Noddy) is never sent
`install_on_arrival`; the PC explains that it needs a USB cable or an update.
