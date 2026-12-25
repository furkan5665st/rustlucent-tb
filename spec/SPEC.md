# rustlucent-tb

A lightweight pure-Rust Windows taskbar appearance tool that reads a `settings.json` (JSONC) configuration file.

At runtime, it applies taskbar appearance states, monitors foreground/maximized windows, Start/Search/Task View, and battery saver state, watches `settings.json` for live edits, and exposes a system tray icon.

It also exposes CLI subcommands for validating configs and resolving the effective taskbar appearance state for a given input snapshot.

## Inputs

- Default desktop mode (no subcommand): runs the Windows taskbar daemon with `%APPDATA%\rustlucent-tb\settings.json`.
- `--config <path>`: overrides the `settings.json` path.
- `--validate <path>`: parses and validates a JSONC `settings.json` file (supports `//` line comments and `$schema`).
- `--resolve-state <path> --state <state> [--window-class <cls>] [--window-title <title>] [--process-name <exe>]`: computes the effective taskbar appearance for a given state.
- `--version`: prints `rustlucent-tb 0.1.0`.
- `--help`: prints usage text.

## Outputs

- `--validate <path>`: prints `OK` on stdout and exits `0` for valid configs.
- `--resolve-state ...`: prints canonical JSON object `{ "source": ..., "accent": ..., "color": ..., "abgr": ..., "show_peek": ..., "show_line": ..., "blur_radius": ... }` on stdout and exits `0`.
- `--version` / `--help`: prints text on stdout and exits `0`.
- Desktop mode: runs until exited from the tray menu.

## Errors

- Missing or unreadable config file: prints an error to stderr and exits `1`.
- Invalid JSON/JSONC, unknown `accent` value, or invalid hex color: prints an error to stderr and exits `2`.
- Unknown CLI flag or invalid `--state`: prints usage/error to stderr and exits `2`.

## Out of scope

- Modifying or patching system packages.
- MSIX packaging and Store submission.
