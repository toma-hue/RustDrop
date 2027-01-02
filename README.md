<p align="center"><img src="assets/on.png" width="112" alt="RustDrop icon"></p>
<h1 align="center">RustDrop</h1>
<p align="center">Quick Share and AirDrop for your PC.<br>Send photos and files to an Android phone or an iPhone, and get them back.</p>

## Android

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/android-dark.png">
  <img src="docs/android-light.png" alt="RustDrop choosing between a Galaxy, a Pixel and an Honor phone, sending a video to the Galaxy, and asking before it receives a photo from the Pixel">
</picture>

Works over the Wi-Fi you're already on, so internet stays on. Made for the Quick Share built into Android phones with Google services: Samsung, Google Pixel, Honor, Oppo, OnePlus, Xiaomi, Vivo, Motorola and others.

## iPhone

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/app-dark.png">
  <img src="docs/app-light.png" alt="RustDrop choosing between an iPhone and an iPad, sending a video, and asking before it receives a photo">
</picture>

Uses AirDrop. It needs the PC's Wi-Fi card for itself, so internet can pause.

## Install

1. Download `RustDrop-Setup.exe` from [Releases](../../releases/latest) and open it. Android is ready after this step.
2. For iPhone, also install [nekodrop](https://github.com/zheznanohana/nekodrop/releases) 3.9.4, the free driver that speaks AirDrop. Check there that it supports your Wi-Fi card.

The installer isn't code-signed, so Windows may say **Windows protected your PC**. Click **More info**, then **Run anyway**. Smart App Control, if it's on, blocks unsigned programs with no such choice.

After installing, RustDrop's icon is by the clock, often behind the **^** arrow. When you first turn on Android, Windows may also ask which networks RustDrop can use. Allow both kinds, or phones can't send to this PC.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/setup-dark.png">
  <img src="docs/setup-light.png" alt="The six pages of the RustDrop installer">
</picture>

## Send to Android

1. Right-click a file, choose **Send to**, then **RustDrop**. On Windows 11, Send to is under **Show more options**. You can also drop files on the window.
2. On the phone, turn on Wi-Fi and Bluetooth, and set Quick Share to **Everyone**.
3. Click the phone when it appears, then accept on the phone. Both screens show the same four-digit code.

## Send to iPhone

1. Right-click a file, choose **Send to**, then **RustDrop**.
2. Turn on the **iPhone** switch. On the iPhone, set AirDrop to **Everyone for 10 Minutes**.
3. Click the iPhone when it appears.

## Receive

1. Click the RustDrop icon by the clock and turn on the switch for your phone.
2. On the phone, tap **Share**, then **Quick Share** or **AirDrop**, then **RustDrop**.
3. Click **Accept**. Nothing is saved before that.

A notification tells you when a transfer is done. Click it to open the file. Programs and other risky file types open their folder instead, and everything you receive is marked as downloaded from outside.

## If a phone doesn't show up

- **Android:** the phone and the PC must be on the same network. Guest networks often keep devices apart. Phones sold without Google services don't have this Quick Share.
- **The phone sees the PC but can't send:** in **Windows Security**, open **Firewall & network protection**, then **Allow an app through firewall**, and tick both boxes for RustDrop.
- **iPhone:** AirDrop goes back to Contacts Only after 10 minutes. If the PC shows up twice, quit the nekodrop window from its own tray icon.

## What happens to your Wi-Fi with AirDrop

1. RustDrop first asks nekodrop to keep you online while it shares. Internet pauses briefly when the iPhone switch turns on or off.
2. If your network can't share the card, internet pauses for one transfer. RustDrop then turns AirDrop off and Wi-Fi comes back. It also turns off after two minutes without a transfer.
3. If internet stays down for 30 seconds while AirDrop is on, RustDrop gives the card back to Windows.

## What has been tested

- **Android:** the encryption gives the same results as OpenSSL, the message fields match Google's published definitions, and files travel intact between two copies of RustDrop's own code. No real phone has been tried yet.
- **iPhone:** both directions work with the same nekodrop engine. Transfers started from RustDrop itself, and staying online during them, haven't been tried yet.

## Light on your PC

The window is a separate process, drawn by the processor instead of the graphics card. Closing it frees everything it used.

| RustDrop 0.4.0, private memory | Window open | By the clock |
|---|---|---|
| All off | 7.4 MB | 3.1 MB |
| Android on | 8.1 MB | 2.6 MB |
| iPhone on | 9 MB | 3 MB |
| iPhone on, nekodrop included | 40 MB | 35 MB |

nekodrop's service uses about 8 MB even when everything is off. CPU was 0% when idle and about 0.2% while looking for devices. Measured once on one Windows 11 PC with 16 threads, over a few seconds each, with no transfer running.

## Build it yourself

```powershell
cargo build --release
.\target\release\rustdrop.exe
```

Run from anywhere but its installed folder, the program is its own installer. `--install` installs without the pages. To remove RustDrop, use **Settings, Apps**.

`cargo test` checks the logic and the Quick Share encryption. `cargo test -- --include-ignored` also uses the real network, Bluetooth and two nekodrop engines. It never takes the Wi-Fi card.

## Credits

AirDrop runs on [nekodrop](https://github.com/zheznanohana/nekodrop) (GPL-2.0), as a separate program. Quick Share is RustDrop's own code, written from [NearDrop](https://github.com/grishka/NearDrop)'s public-domain description of the protocol. RustDrop is under the [MIT License](LICENSE).

AirDrop and iPhone are trademarks of Apple Inc. Android and Quick Share are trademarks of Google LLC. RustDrop is not affiliated with either.
