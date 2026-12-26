# FastMixer

A light audio mixer for Windows that is ready a moment after you sign in.
It mixes microphones, the sound of apps and playback devices, and sends the
mix to any playback device, including a virtual cable such as VB-Cable.

The main use: **your mic plus your desktop sound in a voice call.**

## Why it starts fast

- The audio engine is a small background process with no window. It opens its
  streams first, then shows a tray icon. The settings window is a separate
  process that only starts when you open it.
- "Start with Windows" uses a Task Scheduler logon task, which runs right at
  sign-in instead of waiting in Explorer's delayed startup queue. If the task
  can't be created it falls back to the registry Run key.
- Devices that aren't ready yet at sign-in are retried every half second.
- Audio threads run with Windows' "Pro Audio" scheduling (MMCSS).

`%APPDATA%\fastmixer\fastmixer.log` shows how many milliseconds after launch
each input and output started.

## Setup for calls

1. Install VB-Cable (free, from vb-audio.com) if you don't have it.
2. Run `fastmixer.exe`. If Windows plays to your speakers or headphones,
   the first run sets up:
   - **Mic** (Windows default mic) → **Call mic**
   - **Desktop** (all apps' sound, -6 dB) → **Call mic**
   - **Call mic** output → `CABLE Input`
   and turns on Start with Windows.
3. In your call app (Discord, Zoom, a browser call), choose **CABLE Output**
   as the microphone.

### If Windows plays into CABLE Input (Voicemeeter style)

If your Windows default playback device is `CABLE Input`, every app already
plays into the cable, so the call hears it directly. FastMixer then sets up:

- **Mic** → **Call mic** (`CABLE Input`)
- **Desktop** (all apps' sound) → **Headphones** (your real playback device)

so you hear your apps through FastMixer. The window shows a yellow banner with
a "Set up headphones" button if nothing would reach your ears. Set your call
app's speaker to your headphones, or people in the call will hear themselves.

If you switch the Windows default from `CABLE Input` to your headphones or
speakers while FastMixer runs, apps play there directly, so FastMixer pauses
"Desktop → Headphones" on that device instead of playing every sound a second
time. It picks up again when you switch back to `CABLE Input`. The log shows
"Paused" and "Resumed" lines when this happens.

If people in the call hear themselves, change the Desktop input to
"One app's sound" and pick the app they should hear (browser, game, music).

If your own desktop sound gets quieter during calls, that's a Windows setting:
Sound settings → More sound settings → Communications → "Do nothing".

## Inputs

| Kind | What it captures |
|---|---|
| Microphone or recording device | Any recording device, or the Windows default |
| Everything on a playback device | Loopback of what a playback device plays |
| All apps' sound | Every app except FastMixer itself (Windows 10 2004 or later) |
| One app's sound | One app and its child processes, by exe name |

The window shows each input and output as a channel strip with a fader,
live level meters, a mute button and "send to" buttons for every output.
Each input has gain, mute and "send to" buttons for every output. Each
output has a device, gain and mute. The tray menu has Mute all outputs,
Restart audio, Start with Windows and Quit.

## Files

- `%APPDATA%\fastmixer\config.json`: settings. The engine reloads it when it
  changes; gain and mute changes apply without a restart.
- `%APPDATA%\fastmixer\fastmixer.log` and `settings.log`.

## Command line

- `fastmixer` start the engine if needed and open the window
- `fastmixer --background` engine only (used at sign-in)
- `fastmixer --settings` window only

## Not included yet

- Its own virtual devices (needs a signed Windows driver). Use VB-Cable.
- EQ, compressor, noise gate.

## Microsoft Store (MSIX)

1. In Partner Center, reserve the name FastMixer, then copy its identity
   (Product management → Product identity) into `windows/msix/identity.json`:
   `name` (Package/Identity/Name), `publisher` (Package/Identity/Publisher,
   starting `CN=`) and `publisher_display_name`.
2. On Windows with the Windows SDK installed:
   ```
   cargo build --release
   powershell -File tools/make_msix.ps1 -Exe target/release/fastmixer.exe -OutDir msix
   ```
   This makes `msix/fastmixer-store.msix`, unsigned, to upload in Partner
   Center (the Store signs it). With `-CertPath my.pfx -CertPassword ...` it
   makes a signed `msix/fastmixer.msix` you can install by double-clicking,
   once the certificate is trusted on that PC.
3. CI builds the same package on every push. With the repo secrets
   `MSIX_CERTIFICATE` (base64 of a .pfx) and `MSIX_CERTIFICATE_PASSWORD` it
   makes only the signed `fastmixer.msix`; without them, only the unsigned
   Store copy. `v*` tags set the version from the tag (`v0.2.0` → 0.2.0.0)
   and attach the package to the GitHub release. The certificate's subject
   must equal `publisher` in `identity.json`, or Windows won't install it.

In the Store version, Start with Windows uses the package's startup task
(listed in Windows Settings → Apps → Startup) and is off until you turn it
on. Its settings and log live in the package's own folder:
`%LOCALAPPDATA%\Packages\<FastMixer package>\LocalCache\Roaming\fastmixer`.

`tools/make_icon.py` redraws the icon and every image the package needs.

## Building

```
cargo build --release
```
CI builds `fastmixer-windows-x64.zip` on every push and attaches it to a
GitHub release for `v*` tags.
