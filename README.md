<p align="center">
  <img src="assets/brand/banner.png" alt="Open Omen Hub: fan and thermal control for HP gaming laptops" width="100%">
</p>

<p align="center">
  <a href="#"><img alt="Latest release" src="https://img.shields.io/github/v/release/ethemdemirkaya/Open Omen Hub?style=flat-square&color=FF8A3D&label=release"></a>
  <a href="#"><img alt="Downloads" src="https://img.shields.io/github/downloads/ethemdemirkaya/Open Omen Hub/total?style=flat-square&color=62B9DA"></a>
  <a href="#"><img alt="Build" src="https://img.shields.io/github/actions/workflow/status/ethemdemirkaya/Open Omen Hub/build.yml?branch=main&style=flat-square"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-1C1F24?style=flat-square">
  <img alt="Written in Rust" src="https://img.shields.io/badge/Rust-native-1C1F24?style=flat-square&logo=rust">
  <a href="LICENSE.md"><img alt="GPL-3.0" src="https://img.shields.io/badge/license-GPL--3.0-1C1F24?style=flat-square"></a>
</p>

<p align="center">
  <b>Fans, temperatures, GPU power and keyboard lighting for HP OMEN and Victus laptops.</b><br>
  One small native program instead of OMEN Gaming Hub. Uses about 2 MB of memory in the background.
</p>

<p align="center">
  <a href="#"><b>Download</b></a> ·
  <a href="#features">Features</a> ·
  <a href="#install">Install</a> ·
  <a href="#command-line">Command line</a> ·
  <a href="#faq">FAQ</a> ·
  <a href="#türkçe">Türkçe</a> ·
  <a href="#translations">Translations</a>
</p>

<p align="center">
  <img src="docs/overview.png" alt="Open Omen Hub overview" width="880">
</p>

## Why Open Omen Hub

Measured on a Victus 15-fa1xxx (board 8BC8), same machine, same minute:

| | Open Omen Hub | OmenMon 0.61 |
|---|---|---|
| Memory in the background (private bytes) | **≈ 2–4 MB** | 35 MB |
| Memory with the window open | ≈ 13 MB | — |
| Highest fan speed reached | **5 827 / 5 600 rpm** | 5 417 / 5 220 rpm |
| Fans stop after clicking *Off* (time until the fans read 0 rpm) | 0.2 s | — |
| Runtime needed | none | .NET Framework |
| Kernel driver it installs itself | none | WinRing0 (CVE-2020-14979) |

Open Omen Hub reaches a higher fan speed than the BIOS's own *maximum* switch by asking for full speed in Performance mode directly. On boards known to lock up at full duty, it stays below that point.

## Features

**Cooling**
- Fan programs with a drag-and-drop curve editor. The live temperature is drawn on the chart; double-click adds a point, right-click removes one.
- Automatic (firmware) modes, constant speed, **MAX** and **Off**, switched instantly.
- Safeguards: if the sensors stop answering, a constant speed is not enough at 97 °C, or stopped fans meet 75 °C, control goes back to the firmware. Fans are always handed back on exit and before sleep.
- Separate program on battery; picked up again after sleep.

**Always at hand**
- **Taskbar readout** next to the clock with CPU/GPU temperature and fan speeds. It finds free space by itself, also on taskbars customised with Windhawk, and hides in full-screen games.
- **Quick panel** from the tray: cooling mode, constant-speed sliders, GPU power, refresh rate, keyboard light.
- **Scroll** over the taskbar readout to change the cooling mode, **middle-click** for MAX.
- **Win+F9** next mode, **Win+F8** MAX, **Win+F10** quick panel. Keys 1–5 in the panel.
- The OMEN key opens the panel, the window, cycles modes or runs any command.

**Hardware**
- GPU power: base TGP, raised TGP, raised TGP with Dynamic Boost.
- Hybrid or discrete-only graphics, display refresh rate, display off.
- Four-zone keyboard colours with presets and a colour picker; backlight on/off.
- Nine temperature sensors, real fan tachometers, BIOS and board information.

**Everything else**
- Imports fan programs, colours and preferences from OmenMon.
- 12 languages: English, Türkçe, Deutsch, Français, Español, Italiano, Português, Polski, Русский, Українська, 中文, 日本語. Follows Windows; dark and light themes.
- Features the BIOS of your model does not have are hidden rather than greyed out.
- Every hardware change is written to `%APPDATA%\OpenOmenHub\open-omen-hub.log` for troubleshooting.

| Fans | Keyboard | Quick panel |
|---|---|---|
| ![Fans](docs/fans.png) | ![Keyboard](docs/keyboard.png) | ![Quick panel](docs/panel.png) |

## Install

Download from the [latest release](#):

- **`OpenOmenHub-…-setup.exe`**: installs to Program Files, optionally starts with Windows, and offers the signed [PawnIO](https://pawnio.eu) sensor driver.
- **`OpenOmenHub-…-portable-x64.zip`**: unpack anywhere and run `OpenOmenHub.exe`. Settings stay in `config.toml` next to it.

Open Omen Hub asks for administrator rights because the HP BIOS interface requires them. Started with Windows, it runs through a scheduled task and does not show a UAC prompt.

On its first start Open Omen Hub changes nothing: it reads what the laptop is doing and waits for you. Do not run it alongside OmenMon or OMEN Gaming Hub's fan control; they would overrule each other. *Settings → OmenMon* imports OmenMon's settings and switches it off.

### The sensor driver

| | With PawnIO | BIOS only |
|---|---|---|
| Fan programs, MAX, GPU power, lighting | ✓ | ✓ |
| CPU and GPU temperature | ✓ | ✓ (ACPI and NVML) |
| Chipset, memory and storage sensors | ✓ | — |
| Measured fan speed | ✓ | estimated |
| Stopping the fans | ✓ | — |

PawnIO is signed, and the module Open Omen Hub loads into it can reach the two Embedded Controller ports and nothing else. Open Omen Hub never installs WinRing0; it uses it only if another program has already loaded it.

## Command line

`openomenhubctl` comes with Open Omen Hub and needs an elevated terminal.

```text
openomenhubctl info                     everything the BIOS and EC report
openomenhubctl watch                    live temperatures and fan speeds
openomenhubctl fan auto [MODE]          firmware control: Default, Performance, Cool, ...
openomenhubctl fan max on|off           the BIOS maximum-speed switch
openomenhubctl fan off on|off           stop the fans (needs PawnIO)
openomenhubctl fan set CPU GPU          levels ×100 rpm; reverts after 120 s
openomenhubctl program NAME             run a fan program until Ctrl+C
openomenhubctl gpu power min|med|max    GPU power
openomenhubctl gpu mode hybrid|discrete graphics mode, after a reboot
openomenhubctl cpu pl1|pl4|gpu WATTS    CPU power limits
openomenhubctl color PRESET|RGB:RGB:... keyboard zones
openomenhubctl ec [REG[=VALUE] ...]     read or write Embedded Controller registers
```

`openomenhubctl help` lists everything.

## Compatibility

Developed and measured on a Victus 15-fa1xxx (board 8BC8). Other OMEN and Victus boards follow the mode tables of the Linux kernel's `hp-wmi` driver, the lock-up list of OmenMon-Reborn and the BIOS's own capability flags, but have not been tested by the author. If you have one, please [open an issue](#) with the output of `openomenhubctl info`; a line in the compatibility list helps the next person.

Known limits: per-key RGB keyboards are not supported. Some BIOSes, the 8BC8 among them, accept the backlight command without acting on it; Open Omen Hub notices and tells you to use the backlight key.

Controlling fans by hand can overheat a laptop. Open Omen Hub has safeguards, but use it at your own risk.

## FAQ

**Is it safe?** Open Omen Hub uses the same BIOS calls as HP's own software. It never leaves the fans in manual control: on exit, sleep, a crash of its control loop or missing sensors, the firmware takes over again.

**Does it replace OMEN Gaming Hub?** For fans, temperatures, GPU power, graphics mode and four-zone lighting, yes. It does not do overclocking, network boosting or game libraries.

**Why does MAX take ten seconds?** That is how long the fans need to spin up. The command itself is applied immediately.

**Where are the settings?** `%APPDATA%\OpenOmenHub\config.toml`, or next to `OpenOmenHub.exe` in the portable version. *Settings → Open settings file* opens it.

**How do I try it without an HP laptop?** `OpenOmenHub --demo` runs against a simulated laptop.

## Build

```text
cargo build --release
cargo run --release -- --demo          # simulated laptop, no administrator rights
powershell -File scripts\package.ps1   # portable zip and installer in dist\ (needs Inno Setup)
```

How it stays small: all hardware access runs on one thread, so a slow BIOS call never freezes the window. Windows exist only while open. Drawing goes into a plain bitmap in memory, so neither Direct3D nor the GPU driver is loaded and the discrete GPU is never woken. Fan levels are written when they change and every 30 seconds, not on every tick.

## Translations

Translations live in [`lang/`](lang): one tab-separated file per language, English text on the left and the translation on the right. To add a language or fix a wording, edit or copy a file and open a pull request; a test checks that every string is present.

## Credits

Huge thanks to **[ethemdemirkaya](https://github.com/ethemdemirkaya)** for creating the original project (HPilot) that Open Omen Hub is based on and builds upon.

The BIOS and EC interface was mapped by Piotr Szczepański's [OmenMon](https://github.com/OmenMon/OmenMon), which Open Omen Hub builds on, hence the same licence: [GPL-3.0](LICENSE.md). Board quirks come from the Linux kernel's `hp-wmi` driver and [OmenMon-Reborn](https://github.com/seakyy/OmenMon-Reborn). `assets/pawnio` contains [PawnIO modules](https://github.com/namazso/PawnIO.Modules) (`LpcACPIEC.bin`, `AMDFamily17.bin`) by namazso (LGPL-2.1). `assets/presentmon` contains Intel's [PresentMon](https://github.com/GameTechDev/PresentMon) (MIT) for safe ETW-based FPS monitoring.

Open Omen Hub is not affiliated with or endorsed by HP Inc. OMEN and Victus are trademarks of HP Inc.

---

## Türkçe

HP OMEN ve Victus dizüstüler için fan, sıcaklık, GPU gücü ve klavye ışığı denetimi. OMEN Gaming Hub'ın yerine tek, küçük ve yerel bir program; arka planda yaklaşık 2 MB bellek kullanır.

**Kurulum:** [Son sürümden](#) `OpenOmenHub-…-setup.exe` dosyasını indirip çalıştır. Kurulumda "Windows ile başlat" ve PawnIO sensör sürücüsü seçenekleri var. Kurmadan kullanmak için `portable` zip dosyasını açıp `OpenOmenHub.exe`'yi çalıştırman yeterli.

**Öne çıkanlar:**
- Sürükle-bırak fan eğrisi, Otomatik / Sabit / **MAX** / **Kapalı** modları, anında geçiş.
- Saatin yanında sıcaklık ve fan hızı göstergesi; Windhawk ile özelleştirilmiş görev çubuğunda da boş yeri kendi bulur.
- Göstergenin üstünde fare tekeriyle mod değiştirme, orta tıkla MAX. **Win+F9** sonraki mod, **Win+F8** MAX, **Win+F10** hızlı panel.
- GPU gücü, grafik modu, yenileme hızı, dört bölgeli klavye renkleri.
- OmenMon ayarlarını tek tıkla içe aktarma.

Open Omen Hub ilk açılışta hiçbir şeyi değiştirmez. OmenMon veya OMEN Gaming Hub'ın fan denetimiyle aynı anda çalıştırma; *Ayarlar → OmenMon* ayarlarını alır ve onu kapatır.
