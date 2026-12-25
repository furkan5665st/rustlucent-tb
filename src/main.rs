#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
mod color_picker;
mod config;
#[cfg(windows)]
mod fluent_menu;
mod i18n;
mod platform;
#[cfg(windows)]
mod tap_ipc;

use config::{TaskbarState, WindowSnapshot, default_config_path, load_settings, resolve_state};
use std::path::PathBuf;
use std::process::ExitCode;

const VERSION: &str = "rustlucent-tb 0.1.0";

const USAGE: &str = "\
Usage:
  rustlucent-tb [--config <path>]
  rustlucent-tb --validate <path>
  rustlucent-tb --resolve-state <path> --state <state> [--window-class <cls>] [--window-title <title>] [--process-name <exe>]
  rustlucent-tb --version
  rustlucent-tb --help";

enum Command {
    Help,
    Version,
    Daemon {
        config: PathBuf,
    },
    Validate {
        path: PathBuf,
    },
    ResolveState {
        path: PathBuf,
        state: TaskbarState,
        window_class: Option<String>,
        window_title: Option<String>,
        process_name: Option<String>,
    },
}

fn next_arg(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut config_path: Option<PathBuf> = None;
    let mut validate_path: Option<PathBuf> = None;
    let mut resolve_path: Option<PathBuf> = None;
    let mut state_raw: Option<String> = None;
    let mut window_class: Option<String> = None;
    let mut window_title: Option<String> = None;
    let mut process_name: Option<String> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--version" | "-V" => return Ok(Command::Version),
            "--config" => config_path = Some(PathBuf::from(next_arg(&mut args, "--config")?)),
            "--validate" => validate_path = Some(PathBuf::from(next_arg(&mut args, "--validate")?)),
            "--resolve-state" => {
                resolve_path = Some(PathBuf::from(next_arg(&mut args, "--resolve-state")?))
            }
            "--state" => state_raw = Some(next_arg(&mut args, "--state")?),
            "--window-class" => window_class = Some(next_arg(&mut args, "--window-class")?),
            "--window-title" => window_title = Some(next_arg(&mut args, "--window-title")?),
            "--process-name" => process_name = Some(next_arg(&mut args, "--process-name")?),
            other => return Err(format!("unknown argument '{other}'\n{USAGE}")),
        }
    }

    if validate_path.is_some() && resolve_path.is_some() {
        return Err("cannot combine --validate and --resolve-state".to_owned());
    }
    if let Some(path) = validate_path {
        return Ok(Command::Validate { path });
    }
    if let Some(path) = resolve_path {
        let raw_state =
            state_raw.ok_or_else(|| "--resolve-state requires --state <state>".to_owned())?;
        let state = TaskbarState::parse(&raw_state)?;
        return Ok(Command::ResolveState {
            path,
            state,
            window_class,
            window_title,
            process_name,
        });
    }
    if state_raw.is_some()
        || window_class.is_some()
        || window_title.is_some()
        || process_name.is_some()
    {
        return Err(
            "--state/--window-class/--window-title/--process-name require --resolve-state"
                .to_owned(),
        );
    }

    Ok(Command::Daemon {
        config: config_path.unwrap_or_else(default_config_path),
    })
}

fn run() -> Result<(), (i32, String)> {
    let command = parse_args(std::env::args().skip(1)).map_err(|msg| (2, msg))?;
    match command {
        Command::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Command::Version => {
            println!("{VERSION}");
            Ok(())
        }
        Command::Validate { path } => {
            load_settings(&path).map_err(|err| (err.exit_code(), err.to_string()))?;
            println!("OK");
            Ok(())
        }
        Command::ResolveState {
            path,
            state,
            window_class,
            window_title,
            process_name,
        } => {
            let settings =
                load_settings(&path).map_err(|err| (err.exit_code(), err.to_string()))?;
            let resolved = resolve_state(
                &settings,
                state,
                &WindowSnapshot {
                    window_class: window_class.as_deref(),
                    window_title: window_title.as_deref(),
                    process_name: process_name.as_deref(),
                },
            );
            let json = serde_json::to_string(&resolved)
                .map_err(|err| (2, format!("serialization failed: {err}")))?;
            println!("{json}");
            Ok(())
        }
        Command::Daemon { config } => platform::run_daemon(&config).map_err(|msg| (1, msg)),
    }
}

fn main() -> ExitCode {
    #[cfg(windows)]
    if std::env::args_os().len() > 1 {
        // SAFETY: Attaches to parent terminal only for explicit CLI invocations; daemon mode stays headless.
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, msg)) => {
            eprintln!("{msg}");
            ExitCode::from(code as u8)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_validate_and_resolve_commands() {
        let cmd = parse_args(["--validate", "a.json"].into_iter().map(str::to_owned))
            .expect("valid args");
        assert!(matches!(cmd, Command::Validate { .. }));

        let cmd = parse_args(
            [
                "--resolve-state",
                "a.json",
                "--state",
                "maximized_window",
                "--window-title",
                "İstanbul",
            ]
            .into_iter()
            .map(str::to_owned),
        )
        .expect("valid resolve args");
        assert!(matches!(
            cmd,
            Command::ResolveState {
                state: TaskbarState::MaximizedWindow,
                ..
            }
        ));
    }

    #[test]
    fn rejects_unknown_flag_and_missing_state() {
        assert!(parse_args(["--nope"].into_iter().map(str::to_owned)).is_err());
        assert!(parse_args(["--resolve-state", "a.json"].into_iter().map(str::to_owned)).is_err());
    }
}
