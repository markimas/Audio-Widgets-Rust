# Audio Widgets (Rust)

The **Volume Widget**, the **A/B Output Switcher**, the **A/B Microphone Switcher** and the **Desktop Icons Toggle**, in Rust.
Each one is a single small `.exe`: no PowerShell, no console window, and it starts instantly.

Made for a hidden taskbar on an OLED screen: all the buttons stay invisible until you rest
the cursor on them, and clicks pass straight through them while they're hidden.

## Download

Get the three `.exe` files from the **[latest release](https://github.com/markimas/Audio-Widgets-Rust/releases/latest)**.
No install needed: just run them.

**Windows warning**: when you run a downloaded .exe you will likely see a "Windows protected your PC" screen.
That's normal for unsigned programs from small projects; click **More info**, then **Run anyway**.
**OR** build them yourself (see **Build it yourself** below).

## Build it yourself

Most people can just download the .exe files (see **Download** above). To build from source instead:

1. Install Rust from https://rustup.rs. A black text window opens and asks you to pick an option:
   press **Enter** for the default install. On Windows it will also offer to install Microsoft's
   C++ build tools; say yes.
2. Download this repository (green **Code** button > **Download ZIP**) and unzip it.
3. Double-click `Build.cmd`. When it finishes, the three .exe files are in the same folder.

The first build downloads a few libraries and takes a minute or two.

## Can't find a button? Press Ctrl+Alt+F

All the buttons fade in and rings shrink in around each one (like Windows' Ctrl pointer
locator), then they stay visible for 3 seconds. Starting a program that's already running
does the same thing for that button.

## Volume Widget (`volume-widget.exe`)

| Do this | It does |
|---|---|
| Click | Open the volume panel (Win+Ctrl+V) |
| Mouse wheel | Volume up / down |
| Middle-click | Mute / unmute |
| Drag | Move it (unless locked) |
| Right-click | Lock position, open on hover, start with Windows, exit |

## A/B Output Switcher (`ab-switcher.exe`)

| Do this | It does |
|---|---|
| Click | Swap between group A and group B |
| Mouse wheel | Next device inside the current group |
| Ctrl+Alt+S (anywhere) | Swap A / B |
| Drag | Move it (unless locked) |
| Right-click | Put each output device in A, B or Not used; switch, lock, start with Windows, exit |

## A/B Microphone Switcher (`mic-switcher.exe`)

The same button, but for your microphones (sound input). It runs separately from the
output switcher, so you can use both at once. It starts just above the output switcher.

| Do this | It does |
|---|---|
| Click | Swap between microphone group A and group B |
| Mouse wheel | Next microphone inside the current group |
| Ctrl+Alt+M (anywhere) | Swap A / B |
| Drag | Move it (unless locked) |
| Right-click | Put each input device in A, B or Not used; switch, lock, start with Windows, exit |

Its settings are in `%APPDATA%\ABInputSwitcher\settings-rust.json` and take the same
values as the output switcher's.

## Desktop Icons Toggle (`desktop-icons.exe`)

Same size and look as the Volume Widget. Shows an open eye while your desktop icons are
showing, and a crossed-out eye while they're hidden.

| Do this | It does |
|---|---|
| Click | Hide the desktop icons; click again to bring them back |
| Drag | Move it (unless locked) |
| Right-click | Hide/show icons, lock position, start with Windows, exit |

It flips the same setting as right-click on the desktop > View > Show desktop icons,
so the two always agree.

## Settings

Each program keeps its settings in `settings-rust.json`:

- `%APPDATA%\VolumeWidget\settings-rust.json`
- `%APPDATA%\ABOutputSwitcher\settings-rust.json`
- `%APPDATA%\DesktopIconsToggle\settings-rust.json`

To change size, fade speed, hotkey, colours and so on, close the program, edit the file
in Notepad, and start it again. The values at the top are the ones you'd normally edit:

| Setting | Meaning |
|---|---|
| `Scale` | Size. 1.0 = normal, 1.5 = 50% bigger |
| `IdleOpacity` | 0.0 = invisible when idle, 0.15 = faint ghost |
| `HoverOpacity` | How visible it is under the cursor |
| `FadeMs` | Fade speed in milliseconds |
| `RevealMs` | How long to rest the cursor on it before it appears |
| `HoverDelayMs` | (Volume) delay before "Open on hover" opens the panel |
| `ClickAction` | (Volume) `Mixer`, `QuickSettings` or `SoundSettings` |
| `FlashSeconds` | (A/B) how long it shows the new device after a swap |
| `ShowName` / `NameMaxWidth` | (A/B) show the device name, and how long it may get |
| `Hotkey` | (A/B) swap A/B from anywhere, e.g. `Ctrl+Alt+S`, `Ctrl+Shift+F9`, or `""` for none |
| `LocateHotkey` | Show where both buttons are. Default `Ctrl+Alt+F`, `""` for none |
| `ColorA` / `ColorB` | (A/B) badge colours, e.g. `#FF2F7BEF` |

On the first run, each program copies your position, lock setting and A/B groups from the
PowerShell version's `settings.json`, so nothing has to be set up again.

## Switching over from the PowerShell versions

- Only one copy of each can run. If the PowerShell version is running, right-click it and
  choose **Exit** first.
- **Start with Windows** uses the same startup entry name as the PowerShell versions, so
  turning it on here replaces the old one.

## Logs

If something goes wrong, look in `widget.log` / `switcher.log` / `icons.log` in the same folders as the settings.

## Code layout

| File | What it is |
|---|---|
| `src/widget.rs` | The floating button both programs share: hide/fade, click-through, drag, menu, tooltip |
| `src/canvas.rs` | Drawing (Direct2D onto a see-through window) |
| `src/audio.rs` | Lists output or input devices and sets the default one |
| `src/sys.rs` | Startup entry, single instance, key presses, Windows version |
| `src/log.rs` | The log file |
| `src/bin/volume-widget.rs` | The Volume Widget |
| `src/bin/ab-switcher.rs` | The A/B Output Switcher |
| `src/bin/mic-switcher.rs` | The A/B Microphone Switcher |
| `src/bin/desktop-icons.rs` | The Desktop Icons Toggle |

## License

MIT. See [LICENSE](LICENSE).
