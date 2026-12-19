The first release of Open Omen Hub: fan, temperature, GPU power and keyboard lighting control for HP OMEN and Victus laptops, as one small native Windows program.

### Downloads

| File | |
|---|---|
| `OpenOmenHub-0.1.0-setup.exe` | Installer. Optional start with Windows, optional signed PawnIO sensor driver. |
| `OpenOmenHub-0.1.0-portable-x64.zip` | Unpack and run `OpenOmenHub.exe`; settings stay next to it. |
| `SHA256SUMS.txt` | Checksums. |

The setup is not code-signed yet, so SmartScreen may warn the first time: *More info → Run anyway*.

### Highlights

- Fan programs with a drag-and-drop curve editor; Automatic, constant, **MAX** and **Off**, switched instantly.
- MAX reaches the fans' real ceiling: 5 827 / 5 600 rpm on a Victus 15 (8BC8), against 5 417 / 5 220 rpm for the BIOS maximum switch that OmenMon uses.
- About 2–4 MB of memory in the background (OmenMon: 35 MB on the same machine).
- Taskbar readout beside the clock, also on Windhawk-customised taskbars; scroll over it to change the cooling mode.
- Quick panel with cooling modes, constant-speed sliders, GPU power, refresh rate and keyboard light.
- Win+F9 / Win+F8 / Win+F10 shortcuts, OMEN key actions.
- GPU power levels, hybrid/discrete graphics, four-zone keyboard colours.
- Imports OmenMon's fan programs, colours and preferences.
- `openomenhubctl` command-line tool for BIOS and EC access.
- English and Turkish; dark and light.

### Compatibility

Tested on a Victus 15-fa1xxx (board 8BC8). Other OMEN and Victus boards are expected to work through the BIOS's capability flags and known board quirks; please report yours with the output of `openomenhubctl info`.
