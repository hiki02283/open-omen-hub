# Open Omen Hub

A lightweight, native Rust replacement for **OMEN Gaming Hub** on HP OMEN and Victus laptops — fan curves, live temperatures & wattage, GPU power control, keyboard RGB, quick panel, and a draggable **`Shift+F2`** performance overlay in a single ~1 MB app.

> **Huge thanks to [ethemdemirkaya](https://github.com/ethemdemirkaya)** for creating the original project (**HPilot**) that Open Omen Hub is built on!

---

## Screenshots

### Overview Dashboard
All essential telemetry and controls on one clean screen: live CPU/GPU temperatures & running/max wattage, auto-detected `Chipset` / `RAM` / `NVMe` (or `SSD`/`HDD`) temperatures, fan gauges, CPU/GPU/Memory load bars, fan control modes, GPU power limit, refresh rate, and display actions.

![Overview Dashboard](docs/screenshots/screen-1.png)

### Custom Fan Curve (`Program` Mode)
Drag-and-drop curve editor for CPU and GPU fans. Double-click to add a point, right-click to remove one.

![Fan Curve Editor](docs/screenshots/screen-3.png)

### Keyboard Lighting (`Basic` & `Advanced`)
Full multi-zone control (`Left`, `WASD`, `Middle`, `Right`, `All`), 18 quick color swatches + Off (`Basic`), Hue/Intensity/Saturation sliders (`Advanced`), hex input, and presets (including **Pink**).

![Keyboard Lighting](docs/screenshots/screen-2.png)

### `Shift+F2` Draggable Overlay
Dark, compact, always-on-top HUD showing CPU/GPU temps, watts & load, RAM in `GB`, live network speed (`↓`/`↑`), fan RPM, clickable **FPS** toggle (anti-cheat-safe **Intel PresentMon ETW**), `Auto | MAX | Prog` buttons, and a vertical `Base / High / Max` GPU power rail.

![Shift+F2 Overlay](docs/screenshots/screen-4.png)

### Quick Panel (`OMEN Key` / `Win+F10` / System Tray)
Instant cooling, constant-speed fan sliders, GPU power, keyboard light, refresh rate, and display off controls from anywhere.

![Quick Panel](docs/screenshots/screen-5.png)

---

## What It Does

- **Unified Overview** — CPU & GPU live temp, live/max watts (`AMDFamily17.bin` RAPL for AMD Ryzen + NVML for NVIDIA), CPU/GPU/RAM utilization, and auto-detected `Chipset`, `RAM`, and `NVMe`/`SSD`/`HDD` temperatures.
- **Performance Mode Locked** — BIOS thermal mode is hardcoded to **Performance (`0x31`)** across `Automatic`, `Program`, `Constant`, and `MAX` so your GPU gets full Dynamic Boost headroom controlled directly via **GPU power limit** (`Base` / `High` / `Maximum`).
- **`Shift+F2` Overlay** — Drag anywhere on screen (remembers position), shows live RAM (`GB`), download/upload network speed, fan RPM, quick fan & GPU power toggles, and an optional **FPS** toggle powered by Intel **PresentMon 2.6.1** (pure Windows ETW — zero DLL injection, safe for Valorant Vanguard, CS2 VAC, EAC, and BattlEye).
- **GPU & Display Controls** — Base / High / Maximum TGP, display refresh rate switcher, hybrid/discrete mode (on supported boards), turn display off, and reload colour profile.
- **Keyboard RGB** — Multi-zone & single-zone presets, `Basic` swatch grid + Off button, and `Advanced` Hue/Intensity/Saturation sliders.
- **Taskbar Readout & Quick Panel** — Shows temps/fans beside the clock, hides automatically in fullscreen games, and pops a floating panel on `Win+F10` or the **OMEN key**.
- **All-in-One Installer** — `OpenOmenHub-setup.exe` bundles `OpenOmenHub.exe` (with embedded `LpcACPIEC.bin` + `AMDFamily17.bin`), `PresentMon.exe`, `openomenhubctl.exe`, signed **PawnIO 2.2.0**, and optional permanent **Task Scheduler** autostart (no UAC popup on boot).

---

## How to Use

### Installation
1. Download **`OpenOmenHub-0.2.0-setup.exe`** from the **Releases** page and run it.
2. Keep **Install PawnIO** checked for full EC sensors (`Chipset`, `RAM`, `NVMe`), real fan RPM, fan stop, and AMD CPU wattage.
3. Keep **Start Open Omen Hub with Windows** checked so it launches silently in the system tray (~2 MB RAM) with administrator privileges and **no UAC prompt on boot**.

*(Portable zip is also available — extract and run `OpenOmenHub.exe` alongside `PresentMon.exe`.)*

### Shortcuts & Controls

| Shortcut | Action |
|---|---|
| **`Shift + F2`** | Toggle the draggable performance overlay |
| **`Win + F10`** | Open / close the Quick Panel |
| **`Win + F9`** | Cycle to next cooling mode |
| **`Win + F8`** | Toggle `MAX` fan speed |
| **OMEN Key** | Opens Quick Panel (configurable in *Settings → OMEN key*) |
| **Click `FPS` in Overlay** | Toggle PresentMon ETW FPS tracking `ON` / `OFF` (zero overhead when `OFF`) |

> **Tip:** Close the window with **`X`** (don't *Quit* from the tray) so Open Omen Hub stays ready in the background at ~2 MB RAM — pressing the **OMEN key** or **`Shift+F2`** will respond instantly.

### Command Line (`openomenhubctl`)
Run from an elevated terminal:

```text
openomenhubctl info                     BIOS and EC report
openomenhubctl watch                    live temperatures and fan speeds
openomenhubctl fan auto                 firmware control (Performance)
openomenhubctl fan max on|off           BIOS maximum-speed switch
openomenhubctl fan off on|off           stop the fans (needs PawnIO)
openomenhubctl fan set CPU GPU          levels ×100 rpm (reverts after 120 s)
openomenhubctl gpu power min|med|max    GPU power limit
openomenhubctl color PRESET|RGB:...     keyboard zone colours
```

---

## Build from Source

```powershell
cargo build --release
cargo run --release -- --demo          # simulated laptop, no admin required
powershell -ExecutionPolicy Bypass -File scripts\package.ps1   # portable zip + setup installer (needs Inno Setup)
```

---

## Safety Note

- **GPU sleeping (`D3` state):** When the discrete NVIDIA GPU is powered down in Hybrid/Optimus mode, Open Omen Hub intentionally skips NVML queries so it never wakes the GPU or drains battery.
- **Anti-cheat safety:** The `FPS` toggle uses **Intel PresentMon (Windows ETW)** and never injects DLLs or hooks game APIs.
- **Fan safeguards:** Fans always return to firmware control on exit, before sleep, if sensors stop answering, or on overheating thresholds.

---

## Credits

- **[ethemdemirkaya](https://github.com/ethemdemirkaya)** — Creator of the original project (**HPilot**) that made Open Omen Hub possible.
- **[OmenMon](https://github.com/OmenMon/OmenMon)** by Piotr Szczepański — HP BIOS/EC reverse engineering (GPL-3.0).
- **[OmenMon-Reborn](https://github.com/seakyy/OmenMon-Reborn)** & Linux `hp-wmi` — board quirks and mode tables.
- **[PawnIO.Modules](https://github.com/namazso/PawnIO.Modules)** by namazso — signed `LpcACPIEC.bin` and `AMDFamily17.bin` modules (LGPL-2.1).
- **[Intel PresentMon](https://github.com/GameTechDev/PresentMon)** — safe ETW-based FPS monitoring.

Licensed under **[GPL-3.0](LICENSE.md)**. Open Omen Hub is not affiliated with or endorsed by HP Inc. OMEN and Victus are trademarks of HP Inc.
