<div align="center">

<img src="assets/app.png" width="128" alt="rustlucent-tb" />

# rustlucent-tb

**Lightweight Windows taskbar customization tool written in pure Rust.**

[![Rust](https://img.shields.io/badge/Rust-2024-DEA584?logo=rust&logoColor=white&style=for-the-badge)](https://www.rust-lang.org/)
[![Windows](https://img.shields.io/badge/Windows-x64-0078D4?logo=windows&logoColor=white&style=for-the-badge)](https://www.microsoft.com/windows)
[![RAM](https://img.shields.io/badge/RAM-~1.4_MB-00C853?style=for-the-badge)](#performance)
[![License](https://img.shields.io/badge/License-MIT-blue?style=for-the-badge)](LICENSE)
[![Release](https://img.shields.io/github/v/release/furkan5665st/rustlucent-tb?style=for-the-badge&color=FF6D00)](https://github.com/furkan5665st/rustlucent-tb/releases)

</div>

---

## Features

- Switch the Windows taskbar between Normal, Opaque, Clear, and Acrylic styles.
- Set separate taskbar styles for Desktop, Visible window, Maximized window, Start opened, Search opened, and Task View opened states.
- Change states instantly when switching windows, minimizing, or showing the desktop.
- Customize taskbar color and transparency with a live color picker.
- Toggle the top taskbar border line per state.
- Control everything from a dark, animated system tray menu.
- Automatically match your system language (11 languages supported).
- Optionally start automatically with Windows with no console window.
- Automatically restore the default taskbar appearance when exiting.
- Save and reload settings automatically from a JSON configuration file.

---

## Performance

| Metric | Value |
| :--- | :--- |
| Working Set | **~0.9 - 1.4 MB** |
| Private RAM | **~1.5 - 2.3 MB** |
| `rustlucent-tb.exe` | **~380 KB** |
| `explorer_tap_rs.dll` | **~154 KB** |

---

## Quick Start

1. Download `rustlucent-tb-v0.1.0-x64.zip` from [Releases](https://github.com/furkan5665st/rustlucent-tb/releases) and extract both files into the same folder.
2. Run `rustlucent-tb.exe` and right-click the tray icon.
3. Optionally enable **Open at boot** from the tray menu.

> Note: Blurred **Acrylic** requires Windows **Settings > Personalization > Colors > Transparency effects** to be turned on.

---

## Build from Source

```powershell
cargo build --release --workspace
```

Outputs:
- `target\release\rustlucent-tb.exe`
- `target\release\explorer_tap_rs.dll`

---

## License

This project is licensed under the [MIT License](LICENSE).
