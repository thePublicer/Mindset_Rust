Mindset - an emulator of the 1984 Mindset computer
https://github.com/thePublicer/Mindset_Rust

The first start asks for the system ROM (a 38 KB or 70 KB boot.rom; not
included) and remembers it. Use the menu bar (macOS, Windows), or right-click
in the window or press Ctrl+Shift+M, for floppies, hard disk, cartridges,
display and sound. "Save Settings" keeps your choices for the next start.

macOS: move Mindset.app to Applications. It is not notarized by Apple, so the
  first time macOS refuses to open it: allow it in System Settings > Privacy &
  Security ("Open Anyway").
Windows: run mindset.exe. SmartScreen may warn about an unknown publisher.
Linux: run ./install.sh to add it to your applications menu (for your user
  only), or just run ./mindset. Needs ALSA, udev and X11 (or XWayland).

In a terminal, "mindset --help" lists all options. On macOS the program is
Mindset.app/Contents/MacOS/mindset.

Licence: GPL-2.0-or-later, see LICENSE.
