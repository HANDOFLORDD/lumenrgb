<div align="center">

<img src="assets/lumen-logo.png" width="136" height="136" alt="LumenRGB logo" />

# LUMENRGB

### Ultra-Lightweight SignalRGB Alternative for Windows — Built in Pure Rust
**Sync 1,350+ RGB Motherboards, NVIDIA GPUs, Case Fans, DDR4/DDR5 RAM, AIO Coolers, Keyboards, Mice, Controllers & LAN Strips in one 2.5 MB app.**  
**~2–5 MB Tray RAM instead of 500 MB+ · Zero Subscriptions · Zero Telemetry · Anti-Cheat Safe**

[![Release](https://img.shields.io/github/v/release/HANDOFLORDD/lumenrgb?color=10b981&label=Download&style=for-the-badge)](https://github.com/HANDOFLORDD/lumenrgb/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/HANDOFLORDD/lumenrgb/total?color=0ea5e9&label=Downloads&style=for-the-badge)](https://github.com/HANDOFLORDD/lumenrgb/releases)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-8b5cf6?style=for-the-badge)](LICENSE)
[![Tray RAM](https://img.shields.io/badge/Tray%20RAM-~2%E2%80%935%20MB-06b6d4?style=for-the-badge)](#lumenrgb-vs-signalrgb-icue--openrgb)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-f97316?style=for-the-badge&logo=rust&logoColor=white)](#building-from-source)
[![Windows 10/11](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0ea5e9?style=for-the-badge)](#quick-start-30-seconds)

[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/lumenrgb/)

[Website](https://handoflordd.github.io/#lumenrgb) · [Download Latest Release](https://github.com/HANDOFLORDD/lumenrgb/releases/latest) · [Rustyard Store](https://rustyard.store/apps/lumenrgb/) · [Studio Screenshots](#inside-lumenrgb-studio) · [Supported Hardware (1,350+ Models)](#supported-hardware) · [Add Your Device](CONTRIBUTING_DEVICES.md)

<br />

<img src="assets/lumen-hero.jpg" width="100%" alt="LumenRGB synchronizing RGB case fans, DDR5 RAM, motherboard, mechanical keyboard, mouse, and desk strip in one seamless spatial wave" />

</div>

---

## Inside LumenRGB Studio

Real screenshots of LumenRGB's native OLED Studio UI running 60 FPS Oklab 2D spatial shaders — close the window anytime to drop straight to **~2–5 MB RAM** in the system tray:

<p align="center">
  <img src="assets/screenshots/lumen-scenes.png" width="96%" alt="LumenRGB Scenes Gallery — 24 live Oklab shader scenes with 3.8 MB RAM and 60 FPS telemetry" />
</p>

<table>
  <tr>
    <td align="center" width="50%">
      <img src="assets/screenshots/lumen-studio.png" width="100%" alt="LumenRGB 2D Spatial Field Studio — live PC chassis, ARGB fans, DDR5 RAM, and keyboard 2D shader mapping" />
      <br />
      <b>2D Spatial Field Studio</b> — Real-time Oklab color grading across fans, motherboard, DDR5 RAM &amp; keyboard
    </td>
    <td align="center" width="50%">
      <img src="assets/screenshots/lumen-hardware.png" width="100%" alt="LumenRGB Hardware Rack — 9 synced RGB devices, PawnIO SMBus status, LED Gamma calibration, and 1-click Identify" />
      <br />
      <b>Direct Hardware Bus &amp; Calibration</b> — PawnIO SMBus RAM, per-channel brightness, Identify &amp; LED Gamma
    </td>
  </tr>
</table>

---

## What Is LumenRGB?

Tired of installing **five bloated RGB suites** (Armoury Crate, Corsair iCUE, Razer Synapse, MSI Center, SignalRGB) just to synchronize your PC lighting — and watching them burn **500 MB to 1.2 GB of RAM**, paywall effects behind monthly Pro subscriptions, collect telemetry, or trigger anti-cheat warnings?

**LumenRGB** (formerly *Lumen*) replaces all of them with a single free, open-source pure-Rust desktop application (**2.5 MB** portable binary). Open LumenRGB, let it auto-detect your hardware out of the box across **956 verified native USB HID catalog entries (35 brands)**, **402+ native NVIDIA GPUs via WHQL-signed `nvapi64.dll`**, **6 DDR4/DDR5 SMBus RAM families**, **Windows Dynamic Lighting (`HID LampArray` + ASUS ROG Omni Receiver)**, **QMK OpenRGB / VialRGB / Keychron**, and opt-in **WLED / Govee / Philips WiZ LAN sync**, pick from **24 curated scenes** (plus WASAPI Audio Visualizer, 16×9 Screen Ambilight, GPU Thermal, and Instant Blackout), and close the window to the **system tray at ~2–5 MB RAM**.

- **Single Portable Binary (`lumenrgb.exe`):** Extract anywhere and run — zero installer bloat or background vendor services.
- **System Tray Daemon (~2–5 MB RAM):** Closing the Studio window destroys the UI surface while the 60 FPS Rust hardware engine stays in the Windows system tray.
- **0.0% CPU on Static & Blackout:** The render thread parks on a `Condvar` when lighting is static or blacked out.
- **Perceptual 60 FPS 2D Spatial Shaders:** Real-time Oklab color-space lighting with per-LED PWM gamma calibration (`1.0 – 3.0`).
- **Works 100% Offline, No Account, Zero Telemetry:** LumenRGB makes zero outbound network requests, requires no sign-in or account, and stores all settings in a human-readable JSON config file (`%APPDATA%\LumenRGB\config.json`).
- **Extensible with Declarative JSON Plugins:** Drop a 20-line JSON device plugin into `%APPDATA%\LumenRGB\plugins\` to add custom USB HID hardware without writing Rust.

---

## Quick Start (30 Seconds)

1. **Download** `LumenRGB-v2.2.0-win64-portable.zip` from [**GitHub Releases**](https://github.com/HANDOFLORDD/lumenrgb/releases/latest) — or install in 1 click from the [**Rustyard Store**](https://rustyard.store/apps/lumenrgb/) — and extract `lumenrgb.exe`.
2. **Close conflicting vendor RGB apps** (Armoury Crate, iCUE, Synapse, MSI Center, SignalRGB) so they do not contend for USB HID or SMBus ports.
3. **Run `lumenrgb.exe`** — LumenRGB automatically detects your connected RGB hardware. Choose any of the **24 built-in scenes** and your entire desk synchronizes immediately.
4. **Or install via Scoop (CLI):**
   ```powershell
   scoop bucket add handoflordd https://github.com/HANDOFLORDD/scoop-bucket
   scoop install handoflordd/lumenrgb
   ```

> **Have DDR4/DDR5 RGB RAM?** Install [**PawnIO**](https://pawnio.eu/) once (free, Microsoft-signed, anti-cheat-safe SMBus driver), then **run LumenRGB as Administrator** (or click **RUN AS ADMIN** in the Hardware tab). Enabling **Start at Logon** while running as Administrator registers a silent elevated Windows Scheduled Task (`HighestAvailable`, zero UAC prompt) so PawnIO RAM RGB works automatically after every reboot. All USB motherboards, fan hubs, AIOs, keyboards, mice, and light strips work out of the box without PawnIO or admin rights.

---

## LumenRGB vs. SignalRGB, iCUE & OpenRGB

| | **LumenRGB** | SignalRGB | Vendor Suites (iCUE / Armoury Crate / Synapse) | OpenRGB |
| --- | --- | --- | --- | --- |
| **Background RAM (Tray)** | **~2 – 5 MB** | 350 – 800+ MB | 400 – 1,200+ MB (combined) | ~30 – 80 MB |
| **UI Open RAM** | **~25 – 35 MB** | 500 – 1,200+ MB | 600 – 1,500+ MB | ~50 – 100 MB |
| **Static / Blackout CPU** | **0.0%** (parked) | 1 – 5% continuous | 1 – 5% continuous | Low |
| **2D Spatial Shaders, Audio & Ambilight** | **Yes (60 FPS Oklab, free)** | Paywalled Pro features | Limited / per-brand only | Plugin required |
| **Price & Subscriptions** | **100% Free (GPL-3.0)** | Monthly Pro subscription + ads | Free (locked to 1 brand) | Free (GPL-2.0) |
| **Anti-Cheat Safety (Vanguard / FACEIT / EAC)** | **PawnIO (safe)** | Mixed | Mixed | Legacy WinRing0 (often flagged) |
| **Accounts & Telemetry** | **Zero (100% offline)** | Account + cloud telemetry | Account + heavy background services | Zero |

*(LumenRGB is an independent open-source project and is not affiliated with or endorsed by SignalRGB / WhirlwindFX, OpenRGB, or any hardware vendor listed here.)*

---

## Supported Hardware

LumenRGB ships with **1,358+ verified native hardware entries** — **956 USB HID entries across 35 brands**, **402+ native NVIDIA GPUs (`nvapi64.dll`)**, **6 DDR4/DDR5 SMBus RAM families across 6 host buses via PawnIO**, **Windows Dynamic Lighting (`HID LampArray`)**, **QMK OpenRGB / VialRGB / Keychron**, opt-in **Local LAN RGB Sync (`WLED/DDP`, `Govee`, `Philips WiZ`)**, **JSON device plugins**, and an optional **OpenRGB SDK v0..v5 Bridge**:

| Category | Natively Supported Brands & Hardware Out of the Box |
| --- | --- |
| **NVIDIA GPUs (Anti-Cheat-Safe `nvapi64.dll`)** | **Official NVIDIA Illumination (`ClientIllumZones`)** (RTX 20/30/40/50 Founders Edition & supported AIBs — zero raw I2C), plus **402 PCI 4-tuple + read-only-verified AIB GPUs**: **ASUS ENE RTX 30/40/50** (152 models), **ASUS GTX/RTX 20 Aura** (60 models), **EVGA RTX 30xx Ampere** (60 models), **Palit / Gainward / PNY v2** (62 models), **MSI GTX/RTX v1** (68 models) |
| **Motherboards & ARGB Headers** | **ASUS Aura USB** (15 PIDs: X870/B850/Z890 `0x1BED`, X670/B650/Z790/B550/X570, ROG Aura Terminal, Strix LC III — full per-LED mainboard + 3 Gen2 ARGB channels), **MSI Mystic Light** (123 verified boards across 112/162/185/761-byte protocols, both `0x1462` & AM5/X870/Z890 `0x0DB0:0x0076`), **Gigabyte / AORUS RGB Fusion 2.0** (ITE 8297/8950/5702/5711/5701 + `0x0414:0xA100` + Holtek), **ASRock Polychrome USB** (`0x01A2` & DeskMini `0x01A6`), **NZXT N7 Motherboards**, **HP Omen 30L** |
| **DDR4 / DDR5 RGB RAM (PawnIO SMBus)** | **6 families across 6 SMBus host buses** (AMD PIIX4 Port 0 & Port 1, Intel I801, Intel Skylake/HEDT IMC Bus 0 & Bus 1, Nuvoton NCT6793): **ENE Aura** (G.Skill Trident Z/Neo/Royal/Z5, TeamGroup T-Force Delta, XPG Spectrix, Biwin, Patriot Viper, Silicon Power, GeIL), **Corsair DRAM** (Vengeance RGB Pro / Pro SL / RS / DDR5, Dominator Platinum / **Dominator Titanium DDR5**), **Corsair Vengeance RGB DDR4**, **TeamGroup T-Force Xtreem ARGB DDR4**, **Kingston Fury** (Beast & Renegade DDR4/DDR5), **Crucial Ballistix RGB** |
| **Case Fans, ARGB Hubs & AIO Coolers** | **Corsair** (104 models: **iCUE LINK System Hub**, Commander CORE / CORE XT / PRO, Lighting Node PRO/CORE, **Hydro Platinum / XT AIOs**, LS100, LT100, 1000D), **Thermaltake** (51 Riing Plus/Quad/Trio), **DRGB / Airgoo** (33 ARGB controllers), **NZXT** (26 PIDs: Hue 2, Smart Device V2, RGB & Fan Controller 2019–2024, Kraken X2/X3/2024 Elite/Plus), **Nollie** (16 models: Nollie 1/8/16/32/OS2/FS/Plus & Prism8), **Cooler Master** (15 ARGB / Gen 2 controllers), **Lian Li** (Uni Hub SL, AL, SL-Infinity, SL V2, AL V2, Strimer L-Connect), **AMD Wraith Prism**, **Razer Chroma ARGB Controller (`0x0F1F`)**, **SRGBmods Pico & v1**, **Zalman Z-Sync**, **EK-Loop Connect**, **Skydimo SK0902**, **ThingM blink(1)** |
| **Keyboards, Mice, Headsets, Laptops & Gamepads** | **Razer Chroma** (191 verified devices with strict HID collection matching + Extended/Standard/Custom Matrix), **ASUS ROG Peripherals** (77 keyboards, mice, Balteus, Throne, ROG Ally/Ally X + **ROG Omni Receiver LampArray unlock**), **SteelSeries Prism** (61 Rival, Aerox, Sensei, Apex, QcK & Arctis), **Logitech G Lightsync** (53 named models + universal HID++ 2.0 wired & Lightspeed wireless slots `0x01..0x06`, G203L, G213), **Wooting** (35 PIDs incl. 60HE v2 & 80HE), **HyperX** (33 Alloy, Pulsefire & **QuadCast S / DuoCast / SoloCast 2 mics**), **Cherry & EVision** (39 keyboards), **Redragon** (25 keyboards & mice), **Lenovo Legion** (20 4-zone & per-key laptops), **ROCCAT** (9 AIMO/Sense/Elo), **EVGA** (7 Z15/Z20/X12/X20), **Sony** (5 DualSense / Edge / DualShock 4 USB & Bluetooth), **Glorious** (5 wired & wireless), **Royuan / Attack Shark / Ajazz / Aula**, **Corsair VOID Wireless v2** (`--corsair`), **QMK OpenRGB / VialRGB / Keychron (`0x3434`)**, plus **any Windows Dynamic Lighting (`HID LampArray` `0x0059`)** device |
| **Local LAN Strips, Custom Plugins & Bridge** | Opt-in **Local LAN Sync** (`%APPDATA%\LumenRGB\lan_devices.json`) for **WLED / DDP**, **Govee LAN & Razer RGBIC**, and **Philips WiZ** (0 sockets by default); declarative **JSON Device Plugins** (`%APPDATA%\LumenRGB\plugins\`); optional **OpenRGB SDK v0..v5 Bridge** (`127.0.0.1:6742`, off by default) |

Run `lumenrgb.exe --list-supported` from a terminal to print the complete built-in brand breakdown.

<details>
<summary><strong>Technical Details: 7-Layer Universal Hardware Detection Engine</strong></summary>

LumenRGB scans across 7 conflict-free hardware layers without double-opening HID handles:

1. **Layer 1 — Dedicated High-Speed Native Drivers:** ASUS Aura USB (`0x0B05`), Multi-Bus PawnIO SMBus RAM (6 families across 6 SMBus buses), Royuan / Attack Shark / Ajazz / Aula (`0x3151`), and opt-in cooperative Corsair VOID Wireless v2 (`--corsair`).
2. **Layer 2 — Universal USB HID LampArray (`Usage Page 0x0059`):** Dynamic HID Report Descriptor parser + ASUS ROG Omni Receiver unlock — auto-discovers any keyboard, mouse, controller, light strip, or motherboard supporting Windows Dynamic Lighting.
3. **Layer 3 — Compiled 956-Entry Native USB HID Driver Suite:** 69 clean-room native Rust HID protocols across 35 major brands plus dynamic probing for MSI report sizes, Logitech HID++ 2.0 wireless slots, and QMK OpenRGB / VialRGB / Keychron firmware.
4. **Layer 4 — Community JSON Device Plugins:** Add any USB HID keyboard, mouse, or controller in ~20 lines of JSON with no Rust required — see [`CONTRIBUTING_DEVICES.md`](CONTRIBUTING_DEVICES.md) and [`plugins/examples/`](plugins/examples/).
5. **Layer 5 — Anti-Cheat-Safe NVIDIA GPU RGB (`nvapi64.dll`):** Official `ClientIllumZones` API + 402 PCI 4-tuple read-only-verified NVAPI I2C GPUs (zero WinRing0, zero DDC probing, zero flash writes).
6. **Layer 6 — Opt-In Local LAN Sync (`lan_devices.json`):** Zero-socket-by-default UDP engine for WLED/DDP, Govee LAN/Razer RGBIC, and Philips WiZ (private LAN IPs only).
7. **Layer 7 — Optional OpenRGB SDK v0..v5 Bridge:** Streams LumenRGB's 60 FPS scenes to `127.0.0.1:6742` in volatile `"Direct"` mode. Strictly **off by default** (zero sockets opened unless enabled).

</details>

<details>
<summary><strong>Opt-In Local LAN Sync Example (WLED / Govee / Philips WiZ)</strong></summary>

Create `%APPDATA%\LumenRGB\lan_devices.json` to sync local LAN strips/bulbs (private LAN IPs only; zero sockets are opened when this file is absent):

```json
[
  { "name": "Desk WLED Strip", "protocol": "ddp", "ip": "192.168.1.50", "led_count": 60 },
  { "name": "Govee Desk RGBIC", "protocol": "govee_razer", "ip": "192.168.1.51", "led_count": 15, "gradient": true },
  { "name": "Philips WiZ Lamp", "protocol": "wiz", "ip": "192.168.1.52" }
]
```

Supported `"protocol"` values: `"ddp"` (WLED UDP 4048), `"govee"` (Govee LAN UDP 4003), `"govee_razer"` (Govee per-segment RGBIC UDP 4003), and `"wiz"` (Philips WiZ UDP 38899).

</details>

---

## Features Built for Real Setups

- **24 Curated Lighting Scenes & Custom Themes:** *Jade Obsidian, Neon Nebula, Galaxy Ripples, Dark Magic, Neon Storm, Poison Bloom, Deep Space, Boreal Curtain, Sunset Drive, Obsidian Ember, Warm Tungsten*, plus unlimited saved custom scenes and color grading palettes.
- **18 Real-Time 2D Spatial Shaders (Oklab Color Science):** *Nebula, Jade Flow, Ripples, Aurora, Storm, Visor, Liquid, Ember, Starfield, Prism, Multizone, Breathe, Meteor, Static*, plus reactive modes:
  - **Audio Visualizer (WASAPI Loopback)** — syncs your PC to your music or game audio
  - **16×9 Screen Ambilight** — mirrors your monitor's edge colors onto your desk & PC
  - **GPU Thermal Mode (NVML)** — shifts color smoothly with your NVIDIA GPU temperature
  - **Instant Blackout** — 1-click pitch-black mode for watching movies or gaming in the dark (0.0% CPU)
- **Per-LED Gamma Calibration (`1.0 – 3.0`):** Fixes the washed-out pastel look on linear PWM ARGB fans and strips so deep colors look rich and accurate.
- **Sync All or Split Keyboard Mode:** Sync your entire desk in 1 click, or keep a calm static color on your keyboard while your PC case animates.
- **1-Click Device Identify:** Click **Identify** on any channel to flash only that fan, strip, or RAM stick white for 1.5 seconds.
- **1-Click Privacy-Safe Hardware Report:** Missing a device? Click **Export Report** in the Hardware tab to copy a scrubbed USB `VID:PID` list (zero serial numbers, zero usernames, zero file paths) straight into a GitHub Issue.

---

## Anti-Cheat & Privacy Guarantee

- **No WinRing0:** Many legacy RGB tools still ship vulnerable `WinRing0.sys` kernel drivers flagged by Windows Defender, Valorant Vanguard, FACEIT, and Easy Anti-Cheat. LumenRGB uses [**PawnIO**](https://pawnio.eu/) strictly for optional SMBus RGB RAM control — zero unsigned or vulnerable kernel drivers. See [`docs/PAWNIO_MODULES.md`](docs/PAWNIO_MODULES.md) for upstream hashes of the bundled signed PawnIO SMBus modules.
- **100% Offline & Zero Telemetry:** LumenRGB makes **zero outbound network requests**. No accounts, no analytics, no background update nags, no ads.

---

## Building From Source

Requires Windows 10/11 (x64), [Rust](https://rustup.rs/) (stable MSVC toolchain), and Microsoft Edge WebView2 Runtime (pre-installed on Windows 11).

```powershell
git clone https://github.com/HANDOFLORDD/lumenrgb.git
cd lumenrgb
cargo test --locked
cargo build --release --locked
.\target\release\lumenrgb.exe --test-hw
```

**CLI Flags:**
- `--tray` — Launch minimized directly into the system tray (~2–5 MB RAM).
- `--corsair` — Opt in to cooperative Corsair VOID Wireless v2 headset control (restores hardware control cleanly on exit).
- `--test-hw` — Run a read-only hardware probe and print all detected RGB devices.
- `--list-supported` — Print the built-in 956-entry USB HID + 402-GPU hardware catalog summary.
- `--version` / `-V` — Print version information.
- `--help` / `-h` — Print CLI usage information.

---

## Contributing & Adding Devices

Pull requests, new scenes, and device plugins are very welcome!
- **Add your keyboard, mouse, or fan hub in 5 minutes:** See [`CONTRIBUTING_DEVICES.md`](CONTRIBUTING_DEVICES.md) (JSON plugin guide) or open a PR in `src/hw/`.
- **Contribute themes, shaders, or UI polish:** See [`CONTRIBUTING.md`](CONTRIBUTING.md).
- **Enjoying LumenRGB?** Drop a **⭐ Star on GitHub** to help PC builders escape 1 GB RGB bloatware!

---

## More Pure-Rust Windows Apps (The Rusty Suite)

Replacing gigabytes of bloated Electron &amp; vendor suites with tiny, zero-telemetry GPL-3.0 Rust apps — see all three at [**handoflordd.github.io**](https://handoflordd.github.io/):

| App | What It Replaces | Highlights |
| --- | --- | --- |
| **[RustyNotch](https://github.com/HANDOFLORDD/rustynotch)** | Electron Notch Apps · EarTrumpet · Dropover | **1.9 MB** pure-Rust Direct2D Dynamic Island (`60–360 Hz`, **~15 MB RAM**) with Media Studio, Per-App WASAPI Mixer, Quick Controls, File Shelf, Focus &amp; Gaming Zero-Resource Mode |
| **[RustyStreams](https://github.com/HANDOFLORDD/rustystreams)** | Official Stremio Desktop (Electron / WebView2) | Pure Rust + Slint + lazy `libmpv` — **3–4× faster launch (~0.2s)**, **~92% less idle RAM**, zero login wall, 1-click offline Stremio migration &amp; OLED UI |

---

## License

LumenRGB is licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** — see [`LICENSE`](LICENSE).

- Free to download, inspect, fork, modify, and contribute pull requests.
- Strong copyleft: nobody can take LumenRGB closed-source or lock forks behind a paywall — any modified or redistributed version **must** remain free and open source under GPL-3.0.
