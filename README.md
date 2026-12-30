# TV Tray: LG webOS TV remote for the Windows system tray

🇬🇧 English · 🇮🇹 [Italiano](README.it.md)

A small Windows app that lives in the system tray, next to the clock, and works as an
**LG TV remote control for Windows 10 and 11**. It controls an **LG webOS TV** on the same
network: remote, volume, inputs, apps, on-screen messages, screenshots and image sending, and
turns the TV on with **Wake-on-LAN**.

It works without Developer Mode, without an LG ThinQ account and without installing anything on
the TV. It uses the TV's local control protocol (SSAP, port 3001).

> Tested on an LG TV running webOS 25. Behaviour on other models and versions is not verified.

<p align="center">
  <img src="docs/img/demo-en.gif" alt="Animated demo on the Windows desktop: switching from one saved TV to another from the panel title, then the Keys, Mouse, Numbers and Settings screens" width="720">
</p>

<table>
  <tr>
    <td align="center" valign="top" width="25%">
      <img src="docs/img/panel-en.png" alt="Keys mode" width="200"><br>
      <b>Keys</b><br>
      <sub>Directional pad, volume, inputs and apps, with Menu, Home, Back and Exit.</sub>
    </td>
    <td align="center" valign="top" width="25%">
      <img src="docs/img/mouse-en.png" alt="Mouse mode" width="200"><br>
      <b>Mouse</b><br>
      <sub>Click the area to lock the cursor and use it as a trackpad. Esc releases it.</sub>
    </td>
    <td align="center" valign="top" width="25%">
      <img src="docs/img/numbers-en.png" alt="Number pad" width="200"><br>
      <b>Numbers</b><br>
      <sub>Digits, channel up and down, OK, channel list and dash to pick a channel by number.</sub>
    </td>
    <td align="center" valign="top" width="25%">
      <img src="docs/img/settings-en.png" alt="Settings" width="200"><br>
      <b>Settings</b><br>
      <sub>TV name and address, language, start with Windows and pairing.</sub>
    </td>
  </tr>
</table>

<sub>Illustrative images: the desktop is a mock-up and the IP and MAC addresses are placeholder values.</sub>

## Features

- **Power:** turns the TV off; turns it on with Wake-on-LAN (the MAC address is detected
  automatically the first time you power off from the panel).
- **Sound:** volume up and down, mute.
- **Inputs and apps:** switch input (HDMI…), launch installed apps.
- **Remote:** directional pad with OK, Menu, Home, Back, Exit. In *Mouse* mode, click the area to
  take control: the cursor stays inside it and works as a trackpad (TV pointer) with click, wheel
  and right button = back; *Esc* gives the cursor back.
- **Text:** the PC keyboard types into the active text field on the TV.
- **On-screen message:** shows a notification on the TV.
- **Screenshot:** saves the TV screen to `Downloads\TV Screenshots`.
- **Send image:** shows a JPG or PNG from the PC in the TV's browser. The image is resized to
  1920×1080 before sending; the original is not touched.
- **Language:** English and Italian, selectable in Settings (follows Windows by default).
- **Updates:** when a new version is out, Windows shows a notification and the panel an
  **Update** button that downloads and installs it.
- **TV discovery** on the network with guided pairing; optional start with Windows.
- **Several TVs:** save more than one TV (for example at home and at the office), give each a
  name and switch from the menu that opens on the panel title. At startup, if only one saved TV
  is reachable, it is used; otherwise the last one used stays.

## First run

1. Start TV Tray: the tray icon appears and the panel opens by itself.
2. The app looks for LG TVs on the network. If it finds one it pairs with it; the TV shows a
   pairing request: accept it with the remote.
3. From then on the panel opens with a click on the icon; right-click opens the menu
   (Open panel, Turn TV off, Quit).

The TV must be on and on the same network as the PC. If discovery does not find it, enter the
IP address by hand with **Enter IP**. To add another TV later, click the panel title and choose
**Add TV**.

If pairing fails with “403 Pairing rejected: blacklisted certificate detected”, update to
version 0.4.0 or later: recent webOS firmware rejects the signature that earlier versions sent.

## Where data and keys are stored

- Configuration lives in `%APPDATA%\app.tvtray\config.json`: the saved TVs (name, IP address,
  MAC address and pairing key of each) and the language. Version 0.4.0 converts the single-TV
  file of earlier versions by itself, keeping the pairing; earlier versions cannot read the new
  format.
- The pairing key is **encrypted with Windows data protection (DPAPI)**: it is valid only for your
  user on this PC. If you change user or PC you need to pair again.
- No key is in the code or in the repository. “Remove this TV” in Settings erases its name,
  IP, MAC and key.
- To send images the app briefly opens a small HTTP server on the local network, at an
  unguessable address, and closes it after one hour or at the next send. Windows may ask you to
  allow firewall access.

## Build

You need Rust (MSVC toolchain) and `tauri-cli` 2.x.

```powershell
cd src-tauri
cargo run                 # development build (debug)
cargo tauri build         # NSIS installer in src-tauri\target\release\bundle\nsis
```

The interface is a single `ui/index.html` file (HTML, CSS and JavaScript, no bundler),
embedded in the executable at build time.

The installer has no Windows code-signing certificate: Windows shows the SmartScreen warning on
first run. Updates are signed with the project's own key, and the app refuses any other package.

Releases are prepared with `pwsh tools/release.ps1`, which needs that key and creates the installer
and `latest.json`. Publish both in the same release: installed copies read `latest.json` to find
updates.

## Layout

| Path | Content |
|---|---|
| `ui/index.html` | Panel interface and its English/Italian dictionary |
| `src-tauri/src/main.rs` | Commands, tray, window, configuration |
| `src-tauri/src/ssap.rs` | SSAP client for the TV |
| `src-tauri/src/discovery.rs` | TV discovery on the network |
| `src-tauri/src/dpapi.rs` | Key encryption with DPAPI |
| `src-tauri/src/capture.rs` | Screenshots |
| `src-tauri/src/share.rs` | Temporary server for sending images |
| `src-tauri/src/update.rs` | App updates |
| `src-tauri/src/i18n.rs` | Native messages (English and Italian) |
| `tools/release.ps1` | Signed release build |
| `tools/screenshots/` | Generator of the screenshots and the demo in `docs/img` |

## Roadmap

Deferred ideas are in [`ROADMAP.md`](ROADMAP.md).

## Disclaimer and security

- The software is provided "as is", without warranty of any kind, as stated in the
  [MIT licence](LICENSE). Use it only with devices you own or are allowed to control.
- It collects no data. The only connection outside your local network is to GitHub, to look for
  updates (shortly after start and every 6 hours) and to download them when you ask.
- Third-party licences are listed in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
- To report a security problem, see [`SECURITY.md`](SECURITY.md).

## Acknowledgements

- The permission manifest (`src-tauri/src/pairing.json`) derives from
  [`lgtv2`](https://github.com/hobbyquaker/lgtv2) (MIT licence).
- How the SSAP protocol and Developer Mode work was learned by observing the TV and
  [webOS Dev Manager](https://github.com/webosbrew/dev-manager-desktop) (Apache-2.0);
  none of its code is included.
- TV Tray is not affiliated with LG Electronics. “LG” and “webOS” are trademarks of their
  respective owners.
