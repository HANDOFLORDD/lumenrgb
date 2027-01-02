# Changelog

All notable changes to **LumenRGB** are documented in this file.

## [2.2.0] — 2027-01-02

Huge thanks to **@seyix** for contributing PRs [#11](https://github.com/HANDOFLORDD/lumenrgb/pull/11) & [#12](https://github.com/HANDOFLORDD/lumenrgb/pull/12) (Razer HID control-collection matching, opt-in cooperative Corsair VOID Wireless v2 support, and sleep/resume `HwSlot` race hardening)!

### Massive Native Hardware Expansion (1,358+ Verified Models, Zero New Crates, 2.5 MB Binary)
- **Native Anti-Cheat-Safe NVIDIA GPU RGB (`nvapi64.dll`, zero WinRing0):**
  - Probed via NVIDIA's official WHQL-signed `%SystemRoot%\System32\nvapi64.dll`: supports **Official NVIDIA Illumination (`ClientIllumZones`)** for RTX 20/30/40/50 Founders Edition & supported AIB cards (zero raw I2C), plus **402 PCI 4-tuple + read-only-verified NVAPI I2C models** across **ASUS ENE RTX 30/40/50 (`0x67`, 152 models)**, **ASUS GTX/RTX 20 Aura (`0x29`/`0x2A`, 60 models)**, **EVGA RTX 30xx Ampere (`0x2D`, 60 models)**, **Palit / Gainward / PNY v2 (`0x49`, 62 models)**, and **MSI GTX/RTX v1 (`0x68`, 68 models)**.
- **956 Verified USB HID Catalog Entries Across 35 Brands (69 Native Protocols):**
  - Added **12 new USB HID hardware ecosystems**: **ASUS ROG Peripherals** (77 keyboards, mice, mats, Balteus, Throne & ROG Ally/Ally X), **Corsair iCUE LINK System Hub (`0x0C3F`) & Hydro Platinum/XT AIOs**, **Sony DualSense / DualSense Edge / DualShock 4** (USB + Bluetooth IEEE CRC-32), **Cherry & EVision Keyboards** (39 models), **ROCCAT AIMO / Sense / Elo** (9 models), **DRGB / Airgoo ARGB Controllers** (33 models), **Lenovo Legion 4-Zone & Per-Key Laptops** (20 models), **Redragon Mice** (12 models), **EVGA Z15/Z20/X12/X20** (7 models), **Glorious Wireless** (4 models), **HyperX QuadCast S / DuoCast / SoloCast 2 Microphones**, **HP Omen 30L**, **Gigabyte AORUS Holtek**, and **ThingM blink(1)**.
  - Added **Universal QMK OpenRGB (rev 9..E) + VialRGB + Keychron (`0x3434`)** keyboard probing.
  - Added opt-in cooperative **Corsair VOID Wireless v2** headset control via `--corsair` (PR [#12](https://github.com/HANDOFLORDD/lumenrgb/pull/12)), restoring hardware control cleanly on exit.
- **Opt-In Local LAN RGB Sync (Zero Sockets by Default):**
  - Configure local network lights in `%APPDATA%\LumenRGB\lan_devices.json` for **WLED / DDP** (UDP `4048`, up to 480 LEDs/packet), **Govee LAN** (`colorwc`) & **Govee Razer RGBIC** (per-segment `0xB0` with clean `0xB1` disable on exit), and **Philips WiZ** (UDP `38899` with black-frame `"state":false` handling). Rejects public non-LAN IPs and opens zero sockets when unconfigured.
- **Multi-Bus SMBus RAM Upgrade (6 Families Across 6 Host Buses via PawnIO):**
  - Scans **AMD PIIX4 Port 0 & Port 1**, **Intel I801**, **Intel Skylake/HEDT IMC Bus 0 & Bus 1**, and **Nuvoton NCT6793** without early-returning on empty buses.
  - Added **Corsair Vengeance RGB DDR4** (16/16 `0xBA` signature) and **TeamGroup T-Force Xtreem ARGB DDR4** (17/17 counter table, 15 LEDs) alongside **ENE Aura** (strict DRAM-only filter rejecting motherboard controllers + fixed `0x80A0` apply register), **Corsair DRAM** (real 32-byte `ReadDeviceInfo()` + CRC-8 + `protocol >= 4` + **Dominator Titanium DDR5** + IMC word-write fallback), **Kingston Fury** (added DDR5 `0x13` + brightness init + SPD slot check), and **Crucial Ballistix**.

### Major Protocol & Reliability Bug Fixes Across Existing Drivers
- **HID LampArray (`Usage Page 0x0059`):** Fixed Windows `IOCTL_HID_GET_FEATURE` 32-byte buffer truncation (now 256 bytes), added full HID Report Descriptor parsing for non-default Report IDs, added **ASUS ROG Omni Receiver (`0x0B05:0x1ACE`) LampArray unlock**, raised cap to 1,024 lamps, added `LampMultiUpdate` fallback, and enabled multiple identical LampArray hubs.
- **OpenRGB SDK Bridge (v0..v5):** Upgraded from v3 to full **v0..v5** wire parsing (fixing the v3+ 48-byte mode layout bug that caused LED count fallback to 16), skipped unsolicited notifications, and activated volatile `"Direct"` mode safely without burning device flash.
- **Razer Chroma (PR [#11](https://github.com/HANDOFLORDD/lumenrgb/pull/11) + full audit):** Enforced exact `(interface, usage_page, usage)` HID collection matching across all 191 entries (including dual-firmware BlackWidow V4 / V4 Pro), fixed per-device `led_id` and `report_id`, Standard/Custom/Extended Matrix protocols, and 6-channel Chroma ARGB Controller (`0x0F1F`) zone initialization.
- **Logitech G, Corsair, MSI, Gigabyte, NZXT, Lian Li, Nollie, Thermaltake, Cooler Master, Wooting, SteelSeries & HyperX:** Fixed Logitech `0x8070` `0x3A` zero-flash-wear direct mode (`pkt[16]=0x00`) + multi-device Lightspeed receiver slots, Corsair Commander Core / Bragi hardware-mode restore on exit, MSI 185-byte exact zone offsets, Gigabyte `0x5711`/`0xA100` packets, NZXT 2024 Plus / Kraken X2 / Lift, Lian Li SL V2 (`353B`) & AL (`146B`), Nollie 32CH & FS (`65B`), Thermaltake Quad (`193B`), AMD Wraith Prism exact offsets, SRGBmods 1-indexed channels, Wooting V2 (`257B`) / V3 60HE v2, EK-Loop channel shift, SteelSeries Aerox/Rival 3/QcK, ASUS ROG Ally X (`0x1B4C`) isolation from motherboard Aura, and per-path multi-hub deduplication.
- **Power / Sleep Resume Reliability (PR [#12](https://github.com/HANDOFLORDD/lumenrgb/pull/12)):** Eliminated `HwSlot` sleep/resume blackout race conditions so re-opened hardware cleanly preserves state after wake.

## [2.1.0] — 2027-01-01

Huge thanks to **@P13rlU** for detailed hardware testing on Gigabyte X870 AORUS Elite WiFi7 + Kingston Fury DDR5 and contributing PRs [#8](https://github.com/HANDOFLORDD/lumenrgb/pull/8) & [#10](https://github.com/HANDOFLORDD/lumenrgb/pull/10)!

### Hardware Reliability, Power Events & UX Fixes
- **Kingston Fury DDR5/DDR4 SMBus retries & 12-LED support ([#1](https://github.com/HANDOFLORDD/lumenrgb/issues/1), [#3](https://github.com/HANDOFLORDD/lumenrgb/issues/3), PR [#8](https://github.com/HANDOFLORDD/lumenrgb/pull/8)):** Added escalating backoff retries (30/60/90 ms, releasing the global SMBus mutex between attempts), 10 ms transaction delays, two-pass stick detection, guaranteed RAM frame retry when throttled by the 100 ms Fury interval (fixing `last_ram` gate timing so static blackout/color frames are never dropped), and raised the `ram1`/`ram2` LED cap from 8 to 16 so all 12 DDR5 LEDs illuminate cleanly.
- **Event-driven Windows shutdown, logoff & sleep LED blackout ([#7](https://github.com/HANDOFLORDD/lumenrgb/issues/7)):** Added a zero-CPU hidden top-level Win32 power watcher (`WM_QUERYENDSESSION`, `WM_ENDSESSION`, `WM_POWERBROADCAST` `PBT_APMSUSPEND`) that works even while closed to the tray — parking the render engine, turning off all LEDs cleanly within a bounded 900 ms window, restoring lighting if shutdown is cancelled, and automatically re-opening hardware on wake (`PBT_APMRESUMEAUTOMATIC` / `PBT_APMRESUMESUSPEND`).
- **Elevated logon autostart for PawnIO RAM RGB ([#6](https://github.com/HANDOFLORDD/lumenrgb/issues/6)):** Enabling **Start at Logon** while running as Administrator now registers a silent `HighestAvailable` Windows Task Scheduler logon task (battery-friendly, unlimited runtime, zero UAC prompt, deduplicated against `HKCU\...\Run`) so SMBus RAM RGB works automatically after reboot. Standard-user mode cleanly falls back to `HKCU\...\Run`.
- **Clear PawnIO elevation status & one-click Run as Admin ([#2](https://github.com/HANDOFLORDD/lumenrgb/issues/2), PR [#8](https://github.com/HANDOFLORDD/lumenrgb/pull/8)):** Distinguishes *"PawnIO not installed"* from *"PawnIO installed — run as Administrator for SMBus RAM RGB"*, adds a one-click **RUN AS ADMIN** button with seamless `--replace` single-instance handoff when PawnIO is detected on disk without elevation, and updates `README.md` + `docs/PAWNIO_MODULES.md`.
- **Studio Color Grading Palette editing ([#4](https://github.com/HANDOFLORDD/lumenrgb/issues/4), PR [#8](https://github.com/HANDOFLORDD/lumenrgb/pull/8)):** Fixed stale effect config closures in palette color stop handlers and made the entire stop chip clickable to open the color picker.
- **HID LampArray quit blackout ([#5](https://github.com/HANDOFLORDD/lumenrgb/issues/5), PR [#8](https://github.com/HANDOFLORDD/lumenrgb/pull/8)):** Kept HID LampArray devices (e.g., GIGABYTE `048D:5711`) in host-controlled mode after blackout on quit so device firmware does not relight LEDs.
- **Hardware tab FPS limit selector ([#9](https://github.com/HANDOFLORDD/lumenrgb/issues/9), PR [#10](https://github.com/HANDOFLORDD/lumenrgb/pull/10)):** Added persistent `FPS LIMIT` dropdown (`60 / 45 / 30 / 20`, default `60`) in the Hardware tab to control dynamic engine frame pacing at runtime.

## [2.0.1] — 2026-12-27

- **Animated In-App GitHub Star Prompt:** Added a non-intrusive, strictly local floating copper pill inside the LumenRGB Studio window with smooth spring entrance, specular sheen sweep, and hover pause. Appears after 60s of visible Studio usage, repeats gently every 4–5 hours across restarts/reboots via `%APPDATA%\LumenRGB\config.json`, and stops permanently once starred (opens GitHub strictly on click via `ShellExecuteW`, zero telemetry or background networking).

## [2.0.0] — 2026-12-26

### Renamed to LumenRGB
- Rebranded **Lumen** to **LumenRGB** (`lumenrgb.exe`, `%APPDATA%\LumenRGB\config.json`) to clearly identify it as a pure-Rust SignalRGB alternative.
- Seamless automatic config and plugin migration from legacy `%APPDATA%\Lumen\` installations.

### Massive Hardware Compatibility Expansion (708+ Native USB HID Models + 4 SMBus RAM Families)
- Added compiled-in verified hardware catalog (`src/hw/catalog.rs`) with **708 native USB HID models across 21 brands**:
  - **ASUS Aura USB:** Added `0x1BED` (X870/B850/Z890), `0x1889` (ROG Aura Terminal), and `0x1B29` (ROG Strix LC III).
  - **MSI Mystic Light:** Added 123 verified boards across 112/162/185-byte read-modify-write (`0x52`) and modern 761-byte X870/B850/Z890 (`0x51`) protocols, including `0x0DB0:0x0076`.
  - **Gigabyte / AORUS RGB Fusion 2.0:** Added `0x048D:0x8950` and `0x0414:0xA100` alongside ITE 8297/5702/5711/5701.
  - **ASRock Polychrome USB:** Added DeskMini ARGB (`0x26CE:0x01A6`) alongside `0x01A2`.
  - **Corsair:** Added dedicated **Commander CORE / CORE XT / Capellix** protocol (`0x0C1C`, `0x0C1D`, `0x0C2A`, `0x0C32`, `0x0C3C..0x0C3E`), expanded Lighting Node PRO/CORE (`0x1D00`, `0x1D04`), plus **80 Corsair V1 & V2 Bragi peripherals**.
  - **Lian Li:** Fixed brightness byte (`0x00` = 100%) and added channel fan-count initialization across Uni Hub SL, AL, SL-Infinity (8-ch), SL V2, AL V2, and Strimer L-Connect.
  - **NZXT:** Expanded to all 22 Hue 2, Smart Device V2, RGB & Fan Controller (2019–2024), Kraken X3 / 2024 Elite / Plus, and N7 Motherboard PIDs.
  - **Razer Chroma:** Added **203 verified devices** with exact per-device `tx_id`, real per-LED Extended Matrix Custom Frame, Standard Matrix support, and 6-channel **Razer Chroma ARGB Controller (`0x0F1F`)**.
  - **Logitech G Lightsync:** Added multi-slot Lightspeed wireless receiver probing (`0x01..=0x06` + `0xFF`) for HID++ 2.0 RGB features `0x8071`/`0x8070`, plus dedicated **G203 Lightsync** and **G213** drivers.
  - **SteelSeries Prism:** Added 61 verified Rival, Aerox, Sensei, Apex, QcK Prism, and Arctis models with dedicated Rival 3/Aerox and QcK 2-zone protocols.
  - **Thermaltake Riing:** Added 51 verified Riing Plus, Riing Quad, and Riing Trio controllers.
  - **Nollie ARGB:** Added 18 verified Nollie 1/8/16/32/OS2/Plus and Prism8 controllers.
  - **Cooler Master & AMD:** Added dedicated **AMD Wraith Prism** (`0x2516:0x0051`) cooler protocol plus 15 Cooler Master ARGB / Small ARGB / Gen 2 A1 controllers & peripherals.
  - **HyperX, Wooting, SRGBmods, Zalman, EKWB, Skydimo & QMK:** Added 14 HyperX models, 35 Wooting HE & Legacy PIDs (all XInput/DInput/No-Gamepad modes), SRGBmods Pico & v1, Zalman Z-Sync, EK-Loop Connect, Skydimo SK0902, and live QMK OpenRGB handshake verification.
- Upgraded **PawnIO SMBus RGB RAM Engine** (`src/hw/ene_ram.rs`) to auto-detect and drive **4 major DDR4/DDR5 RAM families** with strict read-only signature checks:
  - **ENE Aura DDR4/DDR5** (G.Skill, TeamGroup, XPG, Biwin, Patriot, Silicon Power, GeIL)
  - **Corsair DRAM DDR4/DDR5** (Vengeance RGB Pro / SL / RS / DDR5, Dominator Platinum / Titanium)
  - **Kingston Fury DDR4/DDR5** (Fury Beast & Fury Renegade)
  - **Crucial Ballistix RGB DDR4**

### Core Fixes, Security Hardening & CLI
- Fixed Windows logon autostart registry key writing (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\LumenRGB`).
- Hardened dynamic library loading (`PawnIOLib.dll` and `nvml.dll` loaded strictly from trusted `%ProgramFiles%` and `%SystemRoot%\System32` paths).
- Deduplicated identical consecutive panel and RAM frames and treated `brightness == 0` as zero-CPU blackout.
- Disabled WebView2 background networking/telemetry flags for strict offline operation.
- Added `--version`, `--help`, and `--list-supported` CLI flags, unit tests, zero-warning Clippy checks, and GitHub Build Provenance Attestation.

## [1.0.0] — 2026-12-21

- Initial release of Lumen — pure-Rust OLED RGB studio with 24 curated scenes, 18 Oklab 2D shaders, WASAPI audio visualizer, 16×9 screen ambilight, NVML thermal mode, and initial 5-layer hardware stack.
