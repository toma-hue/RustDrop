<p align="center"><img src="assets/on.png" width="112" alt="RustDrop icon"></p>
<h1 align="center">RustDrop</h1>
<p align="center">AirDrop for your PC. Send photos and files to an iPhone, and get them back.</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/app-dark.png">
  <img src="docs/app-light.png" alt="RustDrop choosing a device, sending a video, and asking before it receives a photo">
</picture>

## Install

1. Install [nekodrop](https://github.com/zheznanohana/nekodrop/releases) 3.9.4, the free driver that speaks AirDrop. Check there that it supports your Wi-Fi card.
2. Download `RustDrop-Setup.exe` from [Releases](../../releases/latest) and open it.

The installer isn't code-signed, so Windows may warn about an unknown publisher.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/setup-dark.png">
  <img src="docs/setup-light.png" alt="The six pages of the RustDrop installer">
</picture>

## How it works

**Send.** Right-click a file, choose **Send to**, then **RustDrop**. On Windows 11, Send to is under **Show more options**. Click your iPhone when it appears. You can also drop files on the window.

**Receive.** Click the RustDrop icon by the clock and turn it on. On your iPhone, tap **Share**, **AirDrop**, **RustDrop**. Nothing is saved until you accept.

**Open.** A notification tells you when a transfer is done. Click it to open the file. Programs and other risky file types open their folder instead, and everything you receive is marked as downloaded from outside.

On the iPhone, set AirDrop to **Everyone for 10 Minutes**. If the PC shows up twice, quit the nekodrop window from its own tray icon.

## What happens to your Wi-Fi

AirDrop needs the same Wi-Fi card that keeps you online.

1. RustDrop first asks nekodrop to do both jobs at once. Internet pauses briefly when RustDrop turns on or off. This mode hasn't been confirmed on real hardware with RustDrop yet.
2. If your network can't share the card, internet pauses for one transfer. RustDrop then turns itself off and Wi-Fi comes back. It also turns off after two minutes without a transfer.
3. If internet stays down for 30 seconds while RustDrop is on, it gives the card back to Windows.

## Light on your PC

| RustDrop 0.2.0, AirDrop off | CPU | Private memory |
|---|---|---|
| Waiting by the clock | 0.0% | 2.5 MB |
| Window open | 0.0% | 59 MB |

Measured on one Windows 11 PC with 16 threads, over 10 to 20 seconds. nekodrop's own service and app are not included.

## Build it yourself

```powershell
cargo build --release
.\target\release\rustdrop.exe
```

Run from anywhere but its installed folder, the program is its own installer. `--install` installs without the pages. To remove RustDrop, use **Settings, Apps**.

`cargo test` checks the logic. `cargo test -- --include-ignored` also sends a real file between two nekodrop engines, without using the radio.

## Credits

The radio and the AirDrop engine are [nekodrop](https://github.com/zheznanohana/nekodrop)'s (GPL-2.0), run as separate programs. RustDrop's own code is under the [MIT License](LICENSE). AirDrop and iPhone are trademarks of Apple Inc. RustDrop is not affiliated with Apple.
