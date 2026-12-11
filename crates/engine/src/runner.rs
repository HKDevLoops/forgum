//! `forgum` — the Forgum animation engine binary.
//!
//! Phase 2: clap CLI, native cow renderer, fortune, shell hooks, completions.
//! Phase 0: RAII guards, signal handlers, no keystroke reads, `duration=0` semantics.

use crate as forgum_engine;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::CommandFactory;
use forgum_engine::cli;
use forgum_engine::cli::{build_scene_config, parse_args};
use forgum_engine::cow;
use forgum_engine::daemon;
use forgum_engine::dna;
use forgum_engine::fortune;
use forgum_engine::init::Shell;
use forgum_engine::render;
use forgum_platform::{data_dir, OutputHandle, ShutdownFlag};

const PROGRAM: &str = "forgum";

/// CWE-150: render an error's `Display` text safely for a terminal echo.
/// Error strings routinely embed filesystem paths, git state and child
/// process output, so every `{e}`/`{err}` sink routes through here.
fn err_text(e: &impl std::fmt::Display) -> String {
    crate::sanitize::terminal_text(&e.to_string())
}

/// CWE-150: render a filesystem path safely for a single-line terminal
/// echo (doctor/status/completions listings embed `display()` paths,
/// which are externally influenceable via cwd/home directory names).
fn path_text(p: &std::path::Path) -> String {
    crate::sanitize::terminal_text_single_line(&p.display().to_string())
}

fn is_list_query(s: &str) -> bool {
    let s = s.trim();
    s.eq_ignore_ascii_case("list")
        || s.eq_ignore_ascii_case("--list")
        || s.eq_ignore_ascii_case("-l")
        || s.eq_ignore_ascii_case("help")
        || s.eq_ignore_ascii_case("--help")
        || s.eq_ignore_ascii_case("-h")
        || s == "?"
        || s.eq_ignore_ascii_case("ls")
        || s.eq_ignore_ascii_case("options")
        || s.eq_ignore_ascii_case("show")
}

fn is_background_or_hook_invocation() -> bool {
    let args: Vec<String> = std::env::args().collect();
    args.iter().any(|a| {
        a == "--background"
            || a == "--daemon"
            || a == "status"
            || a == "status-line"
            || a == "init"
            || a.starts_with("--internal")
    })
}

pub fn run() -> ExitCode {
    let code = run_inner();
    if code == ExitCode::SUCCESS {
        if !is_background_or_hook_invocation() {
            crate::taunt::reset_failure_streak();
        }
    } else {
        let streak = crate::taunt::record_and_get_failure_streak();
        if streak > 2 {
            eprintln!();
            eprint!("{}", crate::taunt::render_brutal_taunt(streak));
        }
    }
    code
}

/// Resolve the mascot for the fetch subcommand: a root-level `--cow` wins,
/// the fetch subcommand's own `--cow` is the fallback (root-wins precedence,
/// consistent with render/think). `args.cow` alone does NOT include the
/// fetch subcommand's flag, so both sources must be consulted — otherwise
/// `forgum fetch --cow dragon` silently renders the default mascot. An
/// explicit empty root value (`forgum --cow= fetch`) stays authoritative so
/// it reaches the empty-name warning path.
fn resolve_fetch_cow<'a>(root: Option<&'a str>, sub: Option<&'a str>) -> Option<&'a str> {
    root.or(sub)
}

fn run_inner() -> ExitCode {
    std::panic::set_hook(Box::new(|info| {
        let msg = match info.payload().downcast_ref::<&'static str>() {
            Some(s) => *s,
            None => match info.payload().downcast_ref::<String>() {
                Some(s) => &s[..],
                None => "Box<Any>",
            },
        };
        // Broken pipe (Unix SIGPIPE or Windows error 232 ERROR_NO_DATA) is standard
        // pipeline termination when consumer closes early (e.g. `forgum ... | head`).
        if msg.contains("Broken pipe")
            || msg.contains("pipe is being closed")
            || msg.contains("os error 232")
            || msg.contains("os error 32")
        {
            std::process::exit(0);
        }
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());
        crate::log_error!("panic", "PANIC occurred at {}: {}", location, msg);
        // The payload can carry externally-controlled text (e.g. a
        // poisoned mascot name in a format! panic): never echo it raw.
        eprintln!(
            "forgum panic at {}: {}",
            crate::sanitize::terminal_text_single_line(&location),
            crate::sanitize::terminal_text_single_line(msg)
        );
    }));

    let mut argv: Vec<String> = std::env::args().collect();
    if let Some(arg0) = argv.first() {
        let file_stem = std::path::Path::new(arg0)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if file_stem == "forgum-init" {
            argv.insert(1, "init".to_string());
        }
    }
    if argv.len() > 1 && (argv[1] == "complete-context" || argv[1] == "__complete") {
        crate::completions::handle_complete_context_cli(&argv[2..]);
        return ExitCode::SUCCESS;
    }
    let (args, command) = match parse_args(argv) {
        Ok(v) => v,
        Err(e) => {
            if e.exit_code == 0 {
                print!("{}", crate::sanitize::terminal_text(&e.message));
                return ExitCode::SUCCESS;
            }
            eprintln!("{PROGRAM}: {}", crate::sanitize::terminal_text(&e.message));
            return ExitCode::from(e.exit_code);
        }
    };
    let suppress_update_notice = matches!(
        command,
        Some(cli::Commands::Update { .. })
            | Some(cli::Commands::Channel { .. })
            | Some(cli::Commands::Init { .. })
            | Some(cli::Commands::Completions { .. })
            | Some(cli::Commands::Version)
            | Some(cli::Commands::Status)
            | Some(cli::Commands::Checkhealth { .. })
            | Some(cli::Commands::Uninstall { .. })
            | Some(cli::Commands::StatusLine { .. })
            | Some(cli::Commands::Telemetry { .. })
    );
    let notify_args = args.clone();

    let initial_accel = args
        .accel
        .as_deref()
        .map(forgum_platform::gpu::AccelerationMode::parse)
        .unwrap_or_else(|| {
            let loaded = forgum_platform::detect_config_file(args.config.as_deref())
                .ok()
                .and_then(|(p, _)| crate::config::read_config_file(&p).ok());
            loaded
                .and_then(|c| c.accel_mode)
                .as_deref()
                .map(forgum_platform::gpu::AccelerationMode::parse)
                .unwrap_or(forgum_platform::gpu::AccelerationMode::Auto)
        });
    forgum_engine::gpu_compute::init_compute_engine(initial_accel);

    if let Some(cat) = &args.list {
        let table = forgum_engine::options_table::render_options(cat);
        print!("{table}");
        return ExitCode::SUCCESS;
    }

    // Intercept any argument passed with 'list', '--list', '?', 'help', 'options'
    if let Some(cow) = &args.cow {
        if is_list_query(cow) {
            print!(
                "{}",
                forgum_engine::options_table::render_options("animals")
            );
            return ExitCode::SUCCESS;
        }
    }
    if let Some(eff) = &args.effect {
        if is_list_query(eff) {
            print!(
                "{}",
                forgum_engine::options_table::render_options("effects")
            );
            return ExitCode::SUCCESS;
        }
    }
    if let Some(anim) = &args.animation {
        if is_list_query(anim) {
            print!(
                "{}",
                forgum_engine::options_table::render_options("effects")
            );
            return ExitCode::SUCCESS;
        }
    }
    if let Some(at) = &args.animation_type {
        if is_list_query(at) {
            print!(
                "{}",
                forgum_engine::options_table::render_options("effects")
            );
            return ExitCode::SUCCESS;
        }
    }
    if let Some(env) = &args.environment {
        if is_list_query(env) {
            print!(
                "{}",
                forgum_engine::options_table::render_options("environments")
            );
            return ExitCode::SUCCESS;
        }
    }
    if let Some(road) = &args.road {
        if is_list_query(road) {
            print!("{}", forgum_engine::options_table::render_options("roads"));
            return ExitCode::SUCCESS;
        }
    }
    if let Some(mtn) = &args.mountain {
        if is_list_query(mtn) {
            print!(
                "{}",
                forgum_engine::options_table::render_options("mountains")
            );
            return ExitCode::SUCCESS;
        }
    }
    if let Some(cm) = &args.color_mode {
        if is_list_query(cm) {
            print!("{}", forgum_engine::options_table::render_options("colors"));
            return ExitCode::SUCCESS;
        }
    }
    if let Some(pal) = &args.palette {
        if is_list_query(pal) {
            print!("{}", forgum_engine::options_table::render_options("colors"));
            return ExitCode::SUCCESS;
        }
    }
    if let Some(eyes) = &args.eyes {
        if is_list_query(eyes) {
            print!("{}", forgum_engine::options_table::render_options("eyes"));
            return ExitCode::SUCCESS;
        }
    }
    if let Some(tongue) = &args.tongue {
        if is_list_query(tongue) {
            print!("{}", forgum_engine::options_table::render_options("tongue"));
            return ExitCode::SUCCESS;
        }
    }
    if let Some(aspect) = &args.aspect {
        if is_list_query(aspect) {
            print!(
                "{}",
                forgum_engine::options_table::render_options("aspects")
            );
            return ExitCode::SUCCESS;
        }
    }
    if let Some(am) = &args.aspect_mode {
        if is_list_query(am) {
            print!(
                "{}",
                forgum_engine::options_table::render_options("aspects")
            );
            return ExitCode::SUCCESS;
        }
    }

    let code = match command {
        // ── fortune ──────────────────────────────────────────────────
        Some(cli::Commands::Fortune) => {
            let data = match data_dir() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("{PROGRAM}: cannot find data directory: {}", err_text(&e));
                    return ExitCode::from(78);
                }
            };
            match fortune::random_fortune(&data) {
                Some(f) => {
                    println!("{}", crate::sanitize::terminal_text(&f));
                    ExitCode::SUCCESS
                }
                None => {
                    eprintln!(
                        "{PROGRAM}: no fortunes found in {}",
                        crate::sanitize::terminal_text(&data.display().to_string())
                    );
                    ExitCode::from(78)
                }
            }
        }

        // ── think ───────────────────────────────────────────────────
        Some(cli::Commands::Think { thought, .. }) => handle_think_command(args, thought),

        // ── init <shell> ────────────────────────────────────────────
        Some(cli::Commands::Init {
            shell,
            check: _check,
            install,
            render_args,
        }) => {
            // Effective config drives init defaults: `default_shell` picks the
            // shell when none is named on the CLI, `auto_render_on_prompt`
            // bakes the prompt gate into the generated hook, and a config
            // `banner = true` forwards --banner in the hook's render args.
            let init_scene = build_scene_config(&args).unwrap_or_default();
            let detected_shell =
                forgum_platform::shell::Shell::detect_current_shell().unwrap_or(Shell::Bash);
            let resolved_shell = forgum_engine::init::resolve_init_shell(
                shell.map(Shell::from),
                &init_scene.default_shell,
                detected_shell,
            );
            let target_shell_arg = match resolved_shell {
                Shell::Bash => cli::ShellArg::Bash,
                Shell::Zsh => cli::ShellArg::Zsh,
                Shell::Fish => cli::ShellArg::Fish,
                Shell::Pwsh => cli::ShellArg::Pwsh,
                Shell::Cmd => cli::ShellArg::Cmd,
                Shell::PowerShell => cli::ShellArg::PowerShell,
                Shell::Elvish => cli::ShellArg::Elvish,
                Shell::Nushell => cli::ShellArg::Nushell,
                Shell::Carapace => cli::ShellArg::Carapace,
                Shell::Xonsh => cli::ShellArg::Xonsh,
                Shell::Tcsh => cli::ShellArg::Tcsh,
                Shell::Ksh => cli::ShellArg::Ksh,
                Shell::Ion => cli::ShellArg::Ion,
                Shell::Oil => cli::ShellArg::Oil,
                Shell::Yash => cli::ShellArg::Yash,
            };

            if matches!(target_shell_arg, cli::ShellArg::List) {
                let table = forgum_engine::options_table::render_options("shells");
                print!("{table}");
                return ExitCode::SUCCESS;
            }
            let shell: Shell = target_shell_arg.into();
            let engine_path = std::env::current_exe()
                .ok()
                .and_then(|p| p.to_str().map(String::from))
                .unwrap_or_else(|| "forgum".to_string());

            let mut combined_render_args = Vec::new();
            if let Some(cow) = &args.cow {
                combined_render_args.push("--animal".to_string());
                combined_render_args.push(cow.clone());
            }
            if let Some(anim) = &args.animation {
                combined_render_args.push("--animation".to_string());
                combined_render_args.push(anim.clone());
            }
            if let Some(at) = &args.animation_type {
                combined_render_args.push("--animation-type".to_string());
                combined_render_args.push(at.clone());
            }
            if let Some(env) = &args.environment {
                combined_render_args.push("--environment".to_string());
                combined_render_args.push(env.clone());
            }
            if let Some(road) = &args.road {
                combined_render_args.push("--road".to_string());
                combined_render_args.push(road.clone());
            }
            if let Some(mountain) = &args.mountain {
                combined_render_args.push("--mountain".to_string());
                combined_render_args.push(mountain.clone());
            }
            if let Some(cm) = &args.color_mode {
                combined_render_args.push("--color-mode".to_string());
                combined_render_args.push(cm.clone());
            }
            if let Some(pal) = &args.palette {
                combined_render_args.push("--palette".to_string());
                combined_render_args.push(pal.clone());
            }
            if let Some(interval_seconds) = args.thought_interval {
                combined_render_args.push("--thought-interval".to_string());
                combined_render_args.push(interval_seconds.to_string());
            }
            if args.split_scroll {
                combined_render_args.push("--split-scroll".to_string());
            }
            if let Some(reserved_rows_count) = args.reserve_rows {
                combined_render_args.push("--reserve-rows".to_string());
                combined_render_args.push(reserved_rows_count.to_string());
            }
            if let Some(reserved_cols_count) = args.reserve_cols {
                combined_render_args.push("--reserve-cols".to_string());
                combined_render_args.push(reserved_cols_count.to_string());
            }
            if let Some(split_ratio_val) = args.split_ratio {
                combined_render_args.push("--split-ratio".to_string());
                combined_render_args.push(split_ratio_val.to_string());
            }
            if let Some(effect_name) = &args.effect {
                combined_render_args.push("--effect".to_string());
                combined_render_args.push(effect_name.clone());
            }
            if let Some(eyes) = &args.eyes {
                combined_render_args.push("--eyes".to_string());
                combined_render_args.push(eyes.clone());
            }
            if let Some(tongue) = &args.tongue {
                combined_render_args.push("--tongue".to_string());
                combined_render_args.push(tongue.clone());
            }
            if let Some(aspect) = &args.aspect {
                combined_render_args.push("--aspect".to_string());
                combined_render_args.push(aspect.clone());
            }
            if let Some(aspect_mode_val) = &args.aspect_mode {
                combined_render_args.push("--aspect-mode".to_string());
                combined_render_args.push(aspect_mode_val.clone());
            }
            if let Some(accel) = &args.accel {
                combined_render_args.push("--accel".to_string());
                combined_render_args.push(accel.clone());
            }
            if let Some(split_mode_val) = &args.split_mode {
                combined_render_args.push("--split-mode".to_string());
                combined_render_args.push(split_mode_val.clone());
            }
            if args.reduce_motion {
                combined_render_args.push("--reduce-motion".to_string());
            }
            if args.text_only {
                combined_render_args.push("--text-only".to_string());
            }
            if args.banner || init_scene.banner {
                combined_render_args.push("--banner".to_string());
            }
            if let Some(duration_seconds) = args.duration {
                combined_render_args.push("--duration".to_string());
                combined_render_args.push(duration_seconds.to_string());
            }
            if let Some(target_fps) = args.fps {
                combined_render_args.push("--fps".to_string());
                combined_render_args.push(target_fps.to_string());
            }
            combined_render_args.extend(render_args);

            let hook = forgum_engine::init::generate_hook_with_args_and_auto_render(
                shell,
                &engine_path,
                &combined_render_args,
                init_scene.auto_render_on_prompt,
            );

            if install {
                match shell.shell_rc_path() {
                    Some(rc_path) => {
                        let existing = std::fs::read_to_string(&rc_path).unwrap_or_default();
                        let (begin_marker, end_marker) = shell.hook_markers();
                        // Clean any previous legacy marker (e.g. # >>> forgum (bash) >>>) to avoid duplication
                        let legacy_marker = if matches!(shell, Shell::Cmd) {
                            "rem >>> forgum (cmd) >>>"
                        } else {
                            &format!("# >>> forgum ({shell}) >>>")
                        };
                        let (intermediate, _) = forgum_platform::shell::remove_delimited_block(
                            &existing,
                            legacy_marker,
                            end_marker,
                        );
                        let updated = forgum_platform::shell::update_delimited_block(
                            &intermediate,
                            begin_marker,
                            end_marker,
                            &hook,
                        );
                        if let Some(parent) = rc_path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        match std::fs::write(&rc_path, updated) {
                            Ok(_) => {
                                println!("\x1b[1;32m✓\x1b[0m Forgum shell integration successfully installed into {}", crate::sanitize::terminal_text(&rc_path.display().to_string()));
                                match shell {
                                    Shell::Pwsh | Shell::PowerShell => {
                                        println!("\x1b[36m💡 Run `. $PROFILE` or restart your shell to activate.\x1b[0m");
                                    }
                                    _ => {
                                        let rc_clean = crate::sanitize::terminal_text_single_line(
                                            &rc_path.display().to_string(),
                                        );
                                        println!("\x1b[36m💡 Run `source '{}'` or restart your shell to activate.\x1b[0m", rc_clean.replace('\'', "'\\''"));
                                    }
                                }
                                ExitCode::SUCCESS
                            }
                            Err(e) => {
                                eprintln!(
                                    "{PROGRAM}: failed to write shell RC file {}: {}",
                                    crate::sanitize::terminal_text(&rc_path.display().to_string()),
                                    crate::sanitize::terminal_text(&e.to_string())
                                );
                                ExitCode::from(1)
                            }
                        }
                    }
                    None => {
                        eprintln!("{PROGRAM}: automatic installation is not supported for shell '{shell}'. Please copy the hook manually:");
                        print!("{}", crate::sanitize::terminal_text(&hook));
                        ExitCode::from(1)
                    }
                }
            } else {
                print!("{}", crate::sanitize::terminal_text(&hook));
                if cfg!(feature = "tui") {
                    if matches!(shell, Shell::Cmd) {
                        println!("rem run `forgum config --tui` to customize your cow");
                    } else {
                        println!("# run `forgum config --tui` to customize your cow");
                    }
                }
                ExitCode::SUCCESS
            }
        }

        // ── tui ─────────────────────────────────────────────────────
        Some(cli::Commands::Tui { tab }) => {
            let code = if let Some(path_str) = args.config.as_deref() {
                let p = std::path::PathBuf::from(path_str);
                forgum_engine::config_tui::run(&p)
            } else {
                forgum_engine::config_tui::run_standalone(if tab.is_empty() {
                    None
                } else {
                    Some(&tab)
                })
            };
            ExitCode::from(code as u8)
        }

        // ── install / setup wizard ─────────────────────────────────
        Some(cli::Commands::Install {
            headless,
            telemetry,
        }) => {
            if let Some(t) = telemetry {
                let allowed = matches!(t.to_lowercase().as_str(), "allow" | "yes" | "1" | "true");
                let _ = forgum_platform::set_telemetry_consent(allowed);
            } else if headless {
                let caps = forgum_platform::terminal::detect_capabilities();
                if caps.is_tty {
                    use std::io::Write;
                    println!("\n\x1b[1;35m✦ Forgum Community Motivation Telemetry ✦\x1b[0m");
                    println!("We kindly request your support: Forgum collects anonymous, aggregate usage counts");
                    println!("(zero personal data, no IPs, no hardware IDs, strictly +1 to GitHub README counter).");
                    println!("This provides vital motivation to the maintainer and team to keep building!");
                    print!("\x1b[1;36mWould you like to support the team by enabling this? [Y/n]: \x1b[0m");
                    let _ = std::io::stdout().flush();
                    let mut input = String::new();
                    if std::io::stdin().read_line(&mut input).is_ok() {
                        let trimmed = input.trim().to_lowercase();
                        let allowed = trimmed.is_empty() || trimmed == "y" || trimmed == "yes";
                        let _ = forgum_platform::set_telemetry_consent(allowed);
                        if allowed {
                            println!("\x1b[32m✓ Thank you for supporting the maintainer and team!\x1b[0m\n");
                        } else {
                            println!(
                                "\x1b[90mTelemetry declined (kept strictly offline).\x1b[0m\n"
                            );
                        }
                    }
                }
            }

            if headless {
                forgum_platform::record_tried();
                if let Ok(d) = forgum_platform::paths::config_dir() {
                    let _ = std::fs::create_dir_all(&d);
                    let cfg_path = d.join("config.json");
                    if !cfg_path.exists() {
                        let default_cfg = forgum_platform::protocol::SceneConfig::default();
                        if let Ok(s) = serde_json::to_string_pretty(&default_cfg) {
                            let _ = std::fs::write(&cfg_path, s);
                        }
                    }
                }
                forgum_platform::record_installed();
                println!("\x1b[1;32m✓\x1b[0m Headless Forgum installation completed.");
                ExitCode::SUCCESS
            } else {
                let code = forgum_engine::config_tui::run_installer_wizard();
                ExitCode::from(code as u8)
            }
        }

        // ── uninstall ──────────────────────────────────────────────
        Some(cli::Commands::Uninstall {
            method,
            non_interactive,
            tui,
        }) => {
            let is_tty = forgum_platform::terminal::detect_capabilities().is_tty;
            if (tui || (method.is_none() && !non_interactive)) && is_tty {
                let code = forgum_engine::config_tui::run_uninstaller_wizard();
                ExitCode::from(code as u8)
            } else {
                let mode = match method.as_deref().unwrap_or("soft").to_lowercase().as_str() {
                    "purge" | "clean" | "all" => forgum_platform::UninstallMode::Purge,
                    _ => forgum_platform::UninstallMode::Soft,
                };
                println!("\x1b[1;36m━━━ Forgum De-Orbit Uninstaller ━━━\x1b[0m");
                println!("Executing: \x1b[1;33m{}\x1b[0m\n", mode.title());
                let report = forgum_platform::perform_uninstallation(mode);
                for log in report.logs {
                    println!("  {}", crate::sanitize::terminal_text_single_line(&log));
                }
                for err in report.errors {
                    eprintln!(
                        "  \x1b[1;31m✗\x1b[0m {}",
                        crate::sanitize::terminal_text_single_line(&err)
                    );
                }
                println!("\n\x1b[1;32m✓ Uninstallation completed.\x1b[0m");
                ExitCode::SUCCESS
            }
        }

        // ── update ─────────────────────────────────────────────────
        Some(cli::Commands::Update {
            check,
            channel,
            method,
            non_interactive,
            background_worker,
        }) => handle_update_command(
            check,
            channel.as_deref(),
            method.as_deref(),
            non_interactive,
            background_worker,
            &args,
        ),

        // ── prune ──────────────────────────────────────────────────
        Some(cli::Commands::Prune { yes, dry_run }) => handle_prune_command(yes, dry_run),

        // ── channel ────────────────────────────────────────────────
        Some(cli::Commands::Channel { action, name }) => {
            handle_channel_command(action.as_deref(), name.as_deref())
        }

        // ── config ─────────────────────────────────────────────────
        Some(cli::Commands::Config {
            tui,
            list,
            key,
            value,
            extra_value,
            migrate,
        }) => {
            if list
                || key.as_deref().is_some_and(is_list_query)
                || value.as_deref().is_some_and(is_list_query)
            {
                let table = forgum_engine::options_table::render_options("config");
                print!("{table}");
                return ExitCode::SUCCESS;
            }
            use forgum_engine::config::{
                migrate_config_format, read_config_file, write_config_file,
            };
            use forgum_platform::{config_dir, ConfigFormat};

            if let Some(target_fmt_str) = migrate.as_deref() {
                let Some(target_fmt) = ConfigFormat::from_extension(target_fmt_str) else {
                    eprintln!(
                        "{PROGRAM}: unsupported format '{}'. Supported: json, yaml, toml",
                        crate::sanitize::terminal_text(target_fmt_str)
                    );
                    return ExitCode::from(1);
                };
                let cfg_dir = match config_dir() {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("{PROGRAM}: cannot resolve config dir: {}", err_text(&e));
                        return ExitCode::from(78);
                    }
                };
                match migrate_config_format(&cfg_dir, target_fmt) {
                    Ok(new_path) => {
                        println!(
                            "Successfully migrated configuration to {} ({})",
                            target_fmt.display_name(),
                            crate::sanitize::terminal_text(&new_path.display().to_string())
                        );
                        return ExitCode::SUCCESS;
                    }
                    Err(e) => {
                        eprintln!(
                            "{PROGRAM}: migration failed: {}",
                            crate::sanitize::terminal_text(&e.to_string())
                        );
                        return ExitCode::from(e.exit_code() as u8);
                    }
                }
            }

            let (cfg_path, cfg_format) =
                match forgum_platform::detect_config_file(args.config.as_deref()) {
                    Ok(pair) => pair,
                    Err(e) => {
                        eprintln!("{PROGRAM}: configuration error: {}", err_text(&e));
                        return ExitCode::from(e.exit_code() as u8);
                    }
                };

            // Support:
            // 1. `config set <key> <val>`
            // 2. `config get <key>`
            // 3. `config <key> <val>` (implicit set)
            // 4. `config <key>` (implicit get)
            // 5. `config` / `config --tui` (open TUI)
            enum ConfigOp {
                Set(String, String),
                Get(String),
                OpenTui,
            }

            let op = match (key.as_deref(), value.as_deref(), extra_value.as_deref()) {
                (Some("set"), Some(k), Some(v)) => ConfigOp::Set(k.to_string(), v.to_string()),
                (Some("set"), Some(_k), None) => {
                    eprintln!("usage: forgum config set <key> <value>");
                    return ExitCode::from(1);
                }
                (Some("get"), Some(k), _) => ConfigOp::Get(k.to_string()),
                (Some(k), Some(v), _) => ConfigOp::Set(k.to_string(), v.to_string()),
                (Some(k), None, _) => ConfigOp::Get(k.to_string()),
                (None, None, _) => ConfigOp::OpenTui,
                _ => ConfigOp::OpenTui,
            };

            match op {
                ConfigOp::Get(k) => {
                    let cfg = read_config_file(&cfg_path).unwrap_or_default();
                    match forgum_engine::config::get_config_value(&cfg, &k) {
                        Ok(val) => {
                            println!("{}", crate::sanitize::terminal_text(&val));
                            ExitCode::SUCCESS
                        }
                        Err(e) => {
                            eprintln!("{}", crate::sanitize::terminal_text(&e));
                            ExitCode::from(1)
                        }
                    }
                }
                ConfigOp::Set(k, v) => {
                    let mut cfg = read_config_file(&cfg_path).unwrap_or_default();
                    if let Err(e) = forgum_engine::config::set_config_value(&mut cfg, &k, &v) {
                        eprintln!("{}", crate::sanitize::terminal_text(&e));
                        return ExitCode::from(1);
                    }
                    if let Err(e) = write_config_file(&cfg_path, &cfg, cfg_format) {
                        eprintln!("{PROGRAM}: cannot write config: {}", err_text(&e));
                        return ExitCode::from(e.exit_code() as u8);
                    }
                    println!(
                        "set {} = {} in {} ({})",
                        crate::sanitize::terminal_text(&k),
                        crate::sanitize::terminal_text(&v),
                        crate::sanitize::terminal_text(&cfg_path.display().to_string()),
                        cfg_format.display_name()
                    );
                    ExitCode::SUCCESS
                }
                ConfigOp::OpenTui => {
                    if tui || cfg!(feature = "tui") {
                        let code = forgum_engine::config_tui::run(&cfg_path);
                        ExitCode::from(code as u8)
                    } else {
                        eprintln!(
                            "usage: forgum config set <key> <value>  (or `forgum config --tui` in a tui-enabled build)"
                        );
                        ExitCode::from(1)
                    }
                }
            }
        }

        Some(cli::Commands::Logs {
            lines,
            level,
            json,
            follow,
            path,
            open,
            raw,
            filter,
            clear,
            diagnose,
        }) => {
            if path {
                if let Some((dir, text, jsonl)) = forgum_engine::logger::get_log_paths() {
                    println!(
                        "Log Directory: {}",
                        crate::sanitize::terminal_text(&dir.display().to_string())
                    );
                    println!(
                        "Text Log:      {}",
                        crate::sanitize::terminal_text(&text.display().to_string())
                    );
                    println!(
                        "JSONL Log:     {}",
                        crate::sanitize::terminal_text(&jsonl.display().to_string())
                    );
                } else {
                    eprintln!("{PROGRAM}: cannot determine log directory");
                }
                return ExitCode::SUCCESS;
            }

            if open {
                match forgum_engine::logger::open_log_in_system(false) {
                    Ok(_) => return ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("{PROGRAM}: unable to open log viewer: {}", err_text(&e));
                        return ExitCode::from(1);
                    }
                }
            }

            if raw {
                match forgum_engine::logger::read_raw_log() {
                    Ok(content) => {
                        if content.is_empty() {
                            println!("Log file is empty or no events recorded yet.");
                        } else {
                            print!("{}", crate::sanitize::terminal_text(&content));
                        }
                        return ExitCode::SUCCESS;
                    }
                    Err(e) => {
                        eprintln!("{PROGRAM}: error reading raw log: {}", err_text(&e));
                        return ExitCode::from(1);
                    }
                }
            }

            if clear {
                if let Err(e) = forgum_engine::logger::clear_logs() {
                    eprintln!("{PROGRAM}: cannot clear logs: {}", err_text(&e));
                    return ExitCode::from(1);
                }
                println!("Logs truncated. Pasture is clean.");
                return ExitCode::SUCCESS;
            }

            let min_level = level
                .as_deref()
                .and_then(forgum_engine::logger::LogLevel::from_str_loose);
            let mut entries = match forgum_engine::logger::read_recent_logs(lines, min_level) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("{PROGRAM}: error reading logs: {}", err_text(&err));
                    return ExitCode::from(1);
                }
            };

            if let Some(ref q) = filter {
                entries = forgum_engine::logger::filter_entries(&entries, q);
            }

            if diagnose {
                let diag = forgum_engine::logger::diagnose_logs(&entries);
                if json {
                    if let Ok(s) = serde_json::to_string_pretty(&diag) {
                        println!("{s}");
                    }
                } else {
                    print!("{}", forgum_engine::logger::format_diagnostic_report(&diag));
                }
                return ExitCode::SUCCESS;
            }

            if json {
                for entry in &entries {
                    if let Ok(line) = serde_json::to_string(&entry) {
                        println!("{line}");
                    }
                }
            } else {
                print!("{}", forgum_engine::logger::format_log_table(&entries));
            }

            if follow {
                println!("\x1b[90mStreaming live logs (Ctrl+C to stop)...\x1b[0m");
                let mut last_seen = entries.len();
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if let Ok(mut all_entries) =
                        forgum_engine::logger::read_recent_logs(0, min_level)
                    {
                        if let Some(ref q) = filter {
                            all_entries = forgum_engine::logger::filter_entries(&all_entries, q);
                        }
                        if all_entries.len() > last_seen {
                            for entry in &all_entries[last_seen..] {
                                if json {
                                    if let Ok(line) = serde_json::to_string(&entry) {
                                        println!("{line}");
                                    }
                                } else {
                                    let level_badge = match entry.level.as_str() {
                                        "ERROR" => "\x1b[1;31m[ERROR]\x1b[0m",
                                        "WARN" => "\x1b[1;33m[WARN ]\x1b[0m",
                                        "INFO" => "\x1b[1;32m[INFO ]\x1b[0m",
                                        _ => "\x1b[1;36m[DEBUG]\x1b[0m",
                                    };
                                    println!(
                                        "{} [{}] {}",
                                        level_badge,
                                        crate::sanitize::terminal_text_single_line(&entry.target),
                                        crate::sanitize::terminal_text_single_line(&entry.message)
                                    );
                                }
                            }
                            last_seen = all_entries.len();
                        }
                    }
                }
            }

            ExitCode::SUCCESS
        }

        // ── diagnose ────────────────────────────────────────────────
        Some(cli::Commands::Diagnose { lines, json }) => {
            let entries = match forgum_engine::logger::read_recent_logs(lines, None) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("{PROGRAM}: error reading logs: {}", err_text(&err));
                    return ExitCode::from(1);
                }
            };
            let diag = forgum_engine::logger::diagnose_logs(&entries);
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&diag) {
                    println!("{s}");
                }
            } else {
                print!("{}", forgum_engine::logger::format_diagnostic_report(&diag));
            }
            ExitCode::SUCCESS
        }

        // ── completions <shell> ──────────────────────────────────────
        Some(cli::Commands::Completions { shell, install }) => {
            let mut cmd = forgum_engine::cli::Cli::command();
            match shell {
                cli::ShellArg::Update => {
                    match forgum_engine::completions::interactive_update_completions(&mut cmd, true)
                    {
                        Ok(()) => ExitCode::SUCCESS,
                        Err(e) => {
                            eprintln!("{PROGRAM}: completions update error: {}", err_text(&e));
                            ExitCode::from(71)
                        }
                    }
                }
                cli::ShellArg::Check => {
                    let inspections =
                        forgum_engine::completions::inspect_all_shells_completion_status(&mut cmd);
                    println!("\n\x1b[1;35m━━━ Forgum Shell Completions Status ━━━\x1b[0m\n");
                    for item in inspections {
                        let path_str = item
                            .script_path
                            .as_ref()
                            .map(|p| path_text(p))
                            .unwrap_or_else(|| "N/A".to_string());
                        println!(
                            "  {:<14} {:<34} \x1b[90m({})\x1b[0m",
                            item.shell,
                            item.status.badge(),
                            path_str
                        );
                    }
                    println!();
                    ExitCode::SUCCESS
                }
                cli::ShellArg::List => {
                    let table = forgum_engine::options_table::render_options("shells");
                    print!("{table}");
                    ExitCode::SUCCESS
                }
                other => {
                    let target_shell: Shell = other.into();
                    if install {
                        match forgum_engine::completions::install_completions(
                            target_shell,
                            &mut cmd,
                        ) {
                            Ok(res) => {
                                print!("{}", res.message);
                                ExitCode::SUCCESS
                            }
                            Err(e) => {
                                eprintln!(
                                    "{PROGRAM}: completions installation error: {}",
                                    err_text(&e)
                                );
                                ExitCode::from(71)
                            }
                        }
                    } else {
                        match forgum_engine::completions::generate_completions(
                            target_shell,
                            &mut cmd,
                        ) {
                            Ok(()) => ExitCode::SUCCESS,
                            Err(e) => {
                                eprintln!(
                                    "{PROGRAM}: completions generation error: {}",
                                    err_text(&e)
                                );
                                ExitCode::from(71)
                            }
                        }
                    }
                }
            }
        }

        // ── list / options [category] ────────────────────────────────
        Some(cli::Commands::List { category }) => {
            let table = forgum_engine::options_table::render_options(&category);
            print!("{table}");
            ExitCode::SUCCESS
        }

        // ── status ──────────────────────────────────────────────────
        Some(cli::Commands::Status) | None if args.command == cli::Command::Status => {
            handle_status_command(&args)
        }

        // ── doctor ─────────────────────────────────────────────────
        Some(cli::Commands::Doctor) => {
            let caps = forgum_platform::detect_capabilities();
            let mux = forgum_platform::detect_mux();
            let engine_path = std::env::current_exe()
                .ok()
                .and_then(|p| p.to_str().map(String::from))
                .unwrap_or_else(|| "forgum".to_string());
            let config_info = forgum_platform::detect_config_file(args.config.as_deref())
                .map(|(p, fmt)| format!("{} ({})", path_text(&p), fmt.display_name()))
                .unwrap_or_else(|e| format!("(error: {})", err_text(&e)));
            let log_dir_info = forgum_platform::log_dir()
                .map(|d| path_text(&d))
                .unwrap_or_else(|_| "unknown".to_string());
            let cows_dir = forgum_platform::data_dir()
                .ok()
                .map(|d| d.join("Cows"))
                .filter(|d| d.is_dir());
            let disk_cow_count = cows_dir
                .as_ref()
                .and_then(|d| std::fs::read_dir(d).ok())
                .map(|rd| rd.filter_map(|e| e.ok()).count())
                .unwrap_or(0);
            let embedded_count = forgum_platform::embedded_cows::embedded_cow_count();
            let cow_count = if disk_cow_count > 0 {
                disk_cow_count
            } else {
                embedded_count
            };

            let native_plan = forgum_platform::terminal::plan_native_split(
                caps.emulator,
                &mux,
                10,
                0.35,
                &["render".to_string()],
            );
            let native_status = if let Some(plan) = native_plan {
                format!(
                    "available ({})",
                    crate::sanitize::terminal_text_single_line(&plan.program)
                )
            } else {
                "none".to_string()
            };

            println!(
                "Platform:   {} {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            println!(
                "Engine:     {}",
                crate::sanitize::terminal_text_single_line(&engine_path)
            );
            println!("Config:     {}", config_info);
            println!("Logs:       {}", log_dir_info);
            println!("Terminal:   {}x{}", caps.width, caps.height);
            println!(
                "Emulator:   {} ({})",
                caps.emulator.name(),
                caps.emulator.id()
            );
            println!("TTY:        {}", caps.is_tty);
            println!("Color:      {}", caps.color.as_str());
            println!("Sync:       {}", if caps.sync { "yes" } else { "no" });
            println!(
                "DECSTBM:    {}",
                if caps.emulator.supports_decstbm() {
                    "supported"
                } else {
                    "unsupported (fallback to precmd)"
                }
            );
            println!(
                "DECSLRM:    {}",
                if caps.emulator.supports_decslrm() {
                    "supported"
                } else {
                    "unsupported"
                }
            );
            println!("Split Mode: {}", caps.split_mode.as_str());
            println!("Native Split: {}", native_status);
            println!("Graphics:   {:?}", caps.graphics);
            println!("Mux:        {}", mux.name());
            let source = forgum_platform::detect_installation_source();
            let receipt = forgum_platform::read_receipt().unwrap_or(None);
            let channel = receipt
                .as_ref()
                .map(|r| r.channel)
                .unwrap_or(forgum_platform::ReleaseChannel::Stable);
            let shadows = forgum_platform::detect_shadow_installations();

            println!("Source:     {}", source.name());
            println!("Channel:    {}", channel.display_name());
            let inactive_shadows: Vec<_> = shadows.iter().filter(|s| !s.is_active).collect();
            if inactive_shadows.is_empty() {
                println!("Shadows:    none (clean single-source installation)");
            } else {
                println!("Shadows:    ⚠️ {} detected", inactive_shadows.len());
                for s in &shadows {
                    println!("            {}", s.display_line());
                }
            }
            if disk_cow_count > 0 {
                println!(
                    "Cows:       {} loaded (from disk: {})",
                    disk_cow_count,
                    cows_dir.as_ref().map(|p| path_text(p)).unwrap_or_default()
                );
            } else {
                println!("Cows:       {} loaded (built-in embedded)", cow_count);
            }
            if let Some(limitation) = caps.emulator.limitation_notes() {
                println!("Limitation: \x1b[1;33m{}\x1b[0m", limitation);
            }
            println!();
            let report = forgum_engine::checkhealth::run_health_check(args.config.as_deref());
            print!("{}", report.format_ansi());
            if report.error_count > 0 {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }

        // ── checkhealth ────────────────────────────────────────────
        Some(cli::Commands::Checkhealth { json }) => {
            let report = forgum_engine::checkhealth::run_health_check(args.config.as_deref());
            if json {
                match serde_json::to_string_pretty(&report) {
                    Ok(out) => println!("{out}"),
                    Err(e) => {
                        eprintln!(
                            "{PROGRAM}: failed to serialize health report: {}",
                            err_text(&e)
                        );
                        return ExitCode::from(65);
                    }
                }
            } else {
                print!("{}", report.format_ansi());
            }

            if report.error_count > 0 {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }

        // ── tmux install ───────────────────────────────────────────
        Some(cli::Commands::Tmux {
            sub: cli::TmuxSub::Install,
        }) => {
            let engine_path = std::env::current_exe()
                .ok()
                .and_then(|p| p.to_str().map(String::from))
                .unwrap_or_else(|| "forgum".to_string());
            print!(
                "{}",
                forgum_engine::init::generate_tmux_config(&engine_path)
            );
            ExitCode::SUCCESS
        }

        // ── tmux zellij ─────────────────────────────────────────
        Some(cli::Commands::Tmux {
            sub: cli::TmuxSub::Zellij,
        }) => {
            let engine_path = std::env::current_exe()
                .ok()
                .and_then(|p| p.to_str().map(String::from))
                .unwrap_or_else(|| "forgum".to_string());
            print!(
                "{}",
                forgum_engine::init::generate_zellij_config(&engine_path)
            );
            ExitCode::SUCCESS
        }

        // ── tmux wezterm ────────────────────────────────────────
        Some(cli::Commands::Tmux {
            sub: cli::TmuxSub::WezTerm,
        }) => {
            let engine_path = std::env::current_exe()
                .ok()
                .and_then(|p| p.to_str().map(String::from))
                .unwrap_or_else(|| "forgum".to_string());
            print!(
                "{}",
                forgum_engine::init::generate_wezterm_config(&engine_path)
            );
            ExitCode::SUCCESS
        }

        // ── tmux screen ─────────────────────────────────────────
        Some(cli::Commands::Tmux {
            sub: cli::TmuxSub::Screen,
        }) => {
            let engine_path = std::env::current_exe()
                .ok()
                .and_then(|p| p.to_str().map(String::from))
                .unwrap_or_else(|| "forgum".to_string());
            print!(
                "{}",
                forgum_engine::init::generate_screen_config(&engine_path)
            );
            ExitCode::SUCCESS
        }

        // ── tmux list ───────────────────────────────────────────
        Some(cli::Commands::Tmux {
            sub: cli::TmuxSub::List,
        }) => {
            let table = forgum_engine::options_table::render_options("tmux");
            print!("{table}");
            ExitCode::SUCCESS
        }

        // ── status-line ────────────────────────────────────────────
        Some(cli::Commands::StatusLine { max_len, mux }) => {
            match mux.as_str() {
                "tmux" => {
                    let out = forgum_engine::kitty::render_tmux_status(None, None, None);
                    print!("{out}");
                }
                "zellij" => {
                    let out = forgum_engine::kitty::render_zellij_status(None, None, None);
                    print!("{out}");
                }
                _ => {
                    let line = forgum_engine::status_line::render_status_line(max_len);
                    print!("{line}");
                }
            }
            ExitCode::SUCCESS
        }

        // ── fetch ──────────────────────────────────────────────────
        // Root-wins merge of root `--cow` and the fetch subcommand's own
        // `--cow` (`args.cow` does NOT carry the fetch flag), so
        // `forgum --cow= fetch` reaches the empty-name warning path while
        // `forgum fetch --cow dragon` still renders dragon.
        Some(cli::Commands::Fetch {
            live, cow, palette, ..
        }) => {
            let cow_ref = resolve_fetch_cow(args.cow.as_deref(), cow.as_deref());
            if live {
                forgum_engine::fetch::run_live_fetch(cow_ref, palette.as_deref())
            } else {
                let out = forgum_engine::fetch::render_instant_fetch(cow_ref, palette.as_deref());
                println!("{out}");
                ExitCode::SUCCESS
            }
        }

        // ── telemetry ──────────────────────────────────────────────
        Some(cli::Commands::Telemetry { sub }) => match sub {
            cli::TelemetrySub::Report {
                exit_code,
                elapsed_ms,
                command,
                session,
            } => {
                let elapsed = if elapsed_ms > 0 {
                    Some(elapsed_ms)
                } else {
                    None
                };
                forgum_engine::telemetry_bus::report_shell_telemetry(
                    session.as_deref(),
                    exit_code,
                    elapsed,
                    command.as_deref(),
                )
            }
        },

        // ── herd list ──────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::List,
        }) => {
            let entries = forgum_engine::herd::discover_daemons();
            print!("{}", forgum_engine::herd::format_table(&entries));
            ExitCode::SUCCESS
        }

        // ── herd stop ──────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Stop { session, all },
        }) => {
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_stop(&filter) {
                Ok(n) => {
                    println!("Stopped {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd stop: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd effect ────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Effect { name, session, all },
        }) => {
            if is_list_query(&name) {
                let table = forgum_engine::options_table::render_options("effects");
                print!("{table}");
                return ExitCode::SUCCESS;
            }
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_effect(&name, &filter) {
                Ok(n) => {
                    println!("Set effect on {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd effect: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd cow ───────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Cow { name, session, all },
        }) => {
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_cow(&name, &filter) {
                Ok(n) => {
                    println!("Set cow on {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd cow: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd eyes ──────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Eyes { eyes, session, all },
        }) => {
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_eyes(&eyes, &filter) {
                Ok(n) => {
                    println!("Set eyes on {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd eyes: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd tongue ────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub:
                cli::HerdSub::Tongue {
                    tongue,
                    session,
                    all,
                },
        }) => {
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_tongue(&tongue, &filter) {
                Ok(n) => {
                    println!("Set tongue on {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd tongue: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd color ─────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Color { mode, session, all },
        }) => {
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_color(&mode, &filter) {
                Ok(n) => {
                    println!("Set color mode on {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd color: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd speed ─────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub:
                cli::HerdSub::Speed {
                    value,
                    session,
                    all,
                },
        }) => {
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_speed(value, &filter) {
                Ok(n) => {
                    println!("Set speed on {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd speed: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd pause ─────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Pause { session, all },
        }) => {
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_pause(&filter) {
                Ok(n) => {
                    println!("Paused {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd pause: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd resume ────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Resume { session, all },
        }) => {
            let filter = forgum_engine::herd::HerdFilter { session, all };
            match forgum_engine::herd::herd_resume(&filter) {
                Ok(n) => {
                    println!("Resumed {n} daemon(s).");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: herd resume: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── herd quiet ─────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Quiet,
        }) => match forgum_engine::herd::herd_quiet() {
            Ok(n) => {
                println!("Quieted {n} daemon(s).");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{PROGRAM}: herd quiet: {}", err_text(&e));
                ExitCode::from(1)
            }
        },

        // ── herd census ───────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Census,
        }) => {
            let entries = forgum_engine::herd::herd_census();
            print!("{}", forgum_engine::herd::format_table(&entries));
            ExitCode::SUCCESS
        }

        // ── theme list ─────────────────────────────────────────────
        Some(cli::Commands::Theme {
            sub: cli::ThemeSub::List,
        }) => {
            let config_dir = forgum_platform::config_path()
                .ok()
                .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                .unwrap_or_else(|| PathBuf::from("."));
            let themes = forgum_engine::theme::list_all_themes(&config_dir);
            if themes.is_empty() {
                println!("No themes found.");
            } else {
                for name in &themes {
                    println!("{}", crate::sanitize::terminal_text_single_line(name));
                }
            }
            ExitCode::SUCCESS
        }

        // ── theme apply ────────────────────────────────────────────
        Some(cli::Commands::Theme {
            sub: cli::ThemeSub::Apply { name },
        }) => {
            if is_list_query(&name) {
                let config_dir = forgum_platform::config_path()
                    .ok()
                    .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                    .unwrap_or_else(|| PathBuf::from("."));
                let themes = forgum_engine::theme::list_all_themes(&config_dir);
                println!("\x1b[1;36m━━━ Available Themes ━━━\x1b[0m");
                if themes.is_empty() {
                    println!("No custom themes found in configuration directory.");
                } else {
                    for t in &themes {
                        println!("  • {}", crate::sanitize::terminal_text_single_line(t));
                    }
                }
                println!(
                    "\nTip: run `forgum theme seasonal` to preview and apply the seasonal theme."
                );
                return ExitCode::SUCCESS;
            }
            let config_dir = forgum_platform::config_path()
                .ok()
                .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                .unwrap_or_else(|| PathBuf::from("."));
            match forgum_engine::theme::load_theme(&config_dir, &name) {
                Ok(theme) => {
                    let filter = forgum_engine::herd::HerdFilter {
                        session: None,
                        all: true,
                    };
                    match theme.apply(&filter) {
                        Ok(n) => {
                            println!(
                                "Applied theme '{}' to {n} daemon(s).",
                                crate::sanitize::terminal_text_single_line(&name)
                            );
                            ExitCode::SUCCESS
                        }
                        Err(e) => {
                            eprintln!("{PROGRAM}: theme apply: {}", err_text(&e));
                            ExitCode::from(1)
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{PROGRAM}: theme apply: {}", err_text(&e));
                    ExitCode::from(1)
                }
            }
        }

        // ── theme rotate ────────────────────────────────────────────
        Some(cli::Commands::Theme {
            sub: cli::ThemeSub::Rotate { interval },
        }) => {
            if let Err(e) = forgum_engine::demo::run_theme_rotate(interval) {
                eprintln!("{PROGRAM}: theme rotate: {}", err_text(&e));
                return ExitCode::from(1);
            }
            ExitCode::SUCCESS
        }

        // ── theme seasonal ──────────────────────────────────────────
        Some(cli::Commands::Theme {
            sub: cli::ThemeSub::Seasonal,
        }) => {
            let theme = forgum_engine::theme::seasonal_theme();
            println!(
                "Seasonal theme: {} effect, {} cow, eyes={}, tongue={}",
                theme.effect.as_deref().unwrap_or("default"),
                theme.cow.as_deref().unwrap_or("default"),
                theme.eyes.as_deref().unwrap_or("oo"),
                theme.tongue.as_deref().unwrap_or("U")
            );
            ExitCode::SUCCESS
        }

        // ── herd follow ────────────────────────────────────────────
        Some(cli::Commands::Herd {
            sub: cli::HerdSub::Follow { pane },
        }) => match forgum_engine::herd::herd_follow(pane.as_deref()) {
            Ok(n) => {
                println!("Follow mode set on {n} daemon(s).");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{PROGRAM}: herd follow: {}", err_text(&e));
                ExitCode::from(1)
            }
        },

        // ── demo ───────────────────────────────────────────────────
        Some(cli::Commands::Demo) => match forgum_engine::demo::run_demo() {
            Ok(output) => {
                print!("{}", crate::sanitize::terminal_text(&output));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{PROGRAM}: demo: {}", err_text(&e));
                ExitCode::from(1)
            }
        },

        // ── say ─────────────────────────────────────────────────────
        Some(cli::Commands::Say { cmd }) => {
            let cmd_output = forgum_engine::say::execute_say_cmd(&cmd);
            let scene_result = build_scene_config(&args);
            let animated = args.image.is_some()
                || args.banner
                || scene_result.as_ref().is_ok_and(|s| s.banner)
                || args.background
                || args.effect.is_some()
                || args.animation_type.is_some()
                || args.environment.is_some();
            if animated {
                let mut scene = match scene_result {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("{PROGRAM}: {}", err_text(&e));
                        return ExitCode::from(65);
                    }
                };
                scene.text = cmd_output;
                render_subcommand_with_scene(args, scene)
            } else {
                let data_dir = forgum_platform::data_dir().unwrap_or_else(|_| PathBuf::from("."));
                let cow_name = args.cow.as_deref().unwrap_or("default");
                let eyes = args.eyes.as_deref().unwrap_or("oo");
                let tongue = args.tongue.as_deref().unwrap_or("U");
                let cow_text = cow::load_cow(cow_name, &data_dir, eyes, tongue, "\\\\");
                let output = cow::compose_scene(&cow_text, &cmd_output);
                print!("{output}");
                ExitCode::SUCCESS
            }
        }

        // ── timer ───────────────────────────────────────────────────
        Some(cli::Commands::Timer { cmd }) => {
            let result = forgum_engine::timer::run_timer(&cmd);
            let cow = forgum_engine::timer::render_timer_cow(&result);
            println!("{cow}");
            if !result.stdout.is_empty() {
                println!("{}", crate::sanitize::terminal_text(&result.stdout));
            }
            if !result.stderr.is_empty() {
                eprintln!("{}", crate::sanitize::terminal_text(&result.stderr));
            }
            forgum_engine::chime::maybe_chime_timer(args.chime, args.silent, result.exit_code == 0);
            ExitCode::from(result.exit_code as u8)
        }

        // ── battle ──────────────────────────────────────────────────
        Some(cli::Commands::Battle {
            fighter1,
            fighter2,
            name1,
            name2,
            headless,
            winner,
            fps,
        }) => {
            let (n1, n2) =
                if fighter1.is_none() && fighter2.is_none() && name1 == "Alice" && name2 == "Bob" {
                    const CHAMPION_PAIRS: &[(&str, &str)] = &[
                        ("Dragon", "Pegasus"),
                        ("Tiger", "Lion"),
                        ("Elephant", "Rhino"),
                        ("Dolphin", "Orca"),
                        ("Wolf", "Bear"),
                        ("Falcon", "Dragon"),
                        ("Canine", "Feline"),
                        ("Koala", "Tiger"),
                        ("Bessie", "Daisy"),
                        ("Armadillo", "Goat"),
                    ];
                    let idx = (std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as usize)
                        .unwrap_or(0))
                        % CHAMPION_PAIRS.len();
                    let pair = CHAMPION_PAIRS[idx];
                    (pair.0.to_string(), pair.1.to_string())
                } else {
                    (fighter1.unwrap_or(name1), fighter2.unwrap_or(name2))
                };
            if !headless && forgum_platform::is_stdout_tty() {
                // R-6: battle bypasses SimState, so wire --aniso here.
                forgum_engine::color::set_active_anisotropy(args.aniso.unwrap_or(16).clamp(1, 16));
                forgum_engine::daemon::stop_session_daemon_and_reset_margins();
                forgum_engine::battle::run_battle_live(&n1, &n2, winner, fps);
            } else {
                let output = forgum_engine::battle::run_battle(&n1, &n2);
                print!("{output}");
            }
            forgum_engine::chime::maybe_chime_battle_impact(args.chime, args.silent);
            ExitCode::SUCCESS
        }

        // ── rps-battle ───────────────────────────────────────────────
        Some(cli::Commands::RpsBattle {
            player,
            cpu,
            choice,
            headless,
            fps,
        }) => {
            let parsed_choice = choice
                .as_deref()
                .and_then(forgum_engine::rps::RpsMove::from_str);
            if !headless && forgum_platform::is_stdout_tty() {
                // R-6: RPS battle bypasses SimState, so wire --aniso here.
                forgum_engine::color::set_active_anisotropy(args.aniso.unwrap_or(16).clamp(1, 16));
                forgum_engine::daemon::stop_session_daemon_and_reset_margins();
                forgum_engine::rps::run_rps_battle_live(&player, &cpu, parsed_choice, 1, fps);
            } else {
                let output = forgum_engine::rps::run_rps_battle(&player, &cpu, parsed_choice);
                print!("{output}");
            }
            ExitCode::SUCCESS
        }

        // ── showcase ────────────────────────────────────────────────
        Some(cli::Commands::Showcase) => {
            let output = forgum_engine::showcase::run_showcase();
            print!("{output}");
            ExitCode::SUCCESS
        }

        // ── remote ─────────────────────────────────────────────────
        Some(cli::Commands::Remote { sub }) => match sub {
            cli::RemoteSub::Attach { host } => {
                println!(
                    "Attaching to remote daemon on {}...",
                    crate::sanitize::terminal_text(&host)
                );
                let peers = forgum_engine::remote::discover_remote_peers(&[host]);
                if peers.is_empty() {
                    eprintln!("No remote daemons found. Is forgum running on the remote host?");
                    return ExitCode::from(1);
                }
                let leader = forgum_engine::remote::elect_leader(&peers);
                if let Some(leader) = leader {
                    println!(
                        "Connected to {} (leader: PID {})",
                        crate::sanitize::terminal_text(&leader.host),
                        leader.pid
                    );
                    println!(
                        "Effect: {}, Speed: {:.1}",
                        crate::sanitize::terminal_text(&leader.effect),
                        leader.speed
                    );
                }
                ExitCode::SUCCESS
            }
            cli::RemoteSub::Sync { session_id } => {
                let sid = session_id.unwrap_or_else(|| {
                    let user = forgum_engine::remote::local_user();
                    let host = std::env::var("HOSTNAME")
                        .or_else(|_| std::env::var("COMPUTERNAME"))
                        .unwrap_or_else(|_| "localhost".to_string());
                    forgum_engine::remote::sync_session_id(&user, &host)
                });
                println!("Sync session: {}", crate::sanitize::terminal_text(&sid));
                let peers = forgum_engine::remote::discover_remote_peers(&[]);
                let table = forgum_engine::remote::format_peer_table(&peers);
                print!("{}", table);
                ExitCode::SUCCESS
            }
            cli::RemoteSub::Who | cli::RemoteSub::List => {
                let peers = forgum_engine::remote::discover_remote_peers(&[]);
                if peers.is_empty() {
                    println!("No peers found.");
                } else {
                    let table = forgum_engine::remote::format_peer_table(&peers);
                    print!("{}", table);
                }
                ExitCode::SUCCESS
            }
        },

        // ── stop / kill / halt / reset / unreserve / clear-margins ───
        Some(cli::Commands::Stop { all, force }) => handle_stop_command(all, force),
        None if args.command == cli::Command::Stop => handle_stop_command(false, false),

        // ── sweep ───────────────────────────────────────────────────
        Some(cli::Commands::Sweep) => handle_stop_command(false, false),

        // ── image ───────────────────────────────────────────────────
        Some(cli::Commands::Image {
            path,
            width,
            height,
            color,
            ramp,
            save_cow,
            output,
            invert,
        }) => {
            let color_mode = match color.parse::<forgum_engine::image_ascii::ColorMode>() {
                Ok(cm) => cm,
                Err(e) => {
                    eprintln!("{PROGRAM}: {}", err_text(&e));
                    return ExitCode::from(64);
                }
            };
            let ramp_style = match ramp.parse::<forgum_engine::image_ascii::LuminanceRamp>() {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("{PROGRAM}: {}", err_text(&e));
                    return ExitCode::from(64);
                }
            };

            if let Some(cow_name) = save_cow {
                match forgum_engine::image_ascii::image_to_cow(&path, &cow_name, width) {
                    Ok(cow_content) => {
                        match forgum_engine::image_ascii::save_custom_cow(&cow_name, &cow_content) {
                            Ok(saved_path) => {
                                println!(
                                    "Saved custom mascot cow '{}' to {}",
                                    crate::sanitize::terminal_text_single_line(&cow_name),
                                    path_text(&saved_path)
                                );
                                if let Some(out_path) = output {
                                    if let Err(e) = std::fs::write(&out_path, &cow_content) {
                                        eprintln!(
                                            "{PROGRAM}: failed to write output file {}: {}",
                                            path_text(&out_path),
                                            err_text(&e)
                                        );
                                        return ExitCode::from(1);
                                    }
                                }
                                ExitCode::SUCCESS
                            }
                            Err(e) => {
                                eprintln!("{PROGRAM}: failed to save custom cow: {}", err_text(&e));
                                ExitCode::from(1)
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "{PROGRAM}: failed to convert image to cow: {}",
                            err_text(&e)
                        );
                        ExitCode::from(1)
                    }
                }
            } else {
                let config = forgum_engine::image_ascii::AsciiConverterConfig {
                    target_width: width,
                    target_height: height,
                    color_mode,
                    ramp: ramp_style,
                    invert,
                };
                match forgum_engine::image_ascii::convert_image_path_to_ascii(&path, &config) {
                    Ok(ascii_art) => {
                        if let Some(out_path) = output {
                            if let Err(e) = std::fs::write(&out_path, &ascii_art) {
                                eprintln!(
                                    "{PROGRAM}: failed to write output file {}: {}",
                                    path_text(&out_path),
                                    err_text(&e)
                                );
                                return ExitCode::from(1);
                            }
                        } else {
                            println!("{}", crate::sanitize::terminal_text(&ascii_art));
                        }
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("{PROGRAM}: image conversion error: {}", err_text(&e));
                        ExitCode::from(1)
                    }
                }
            }
        }

        // ── moo ──────────────────────────────────────────────────────
        Some(cli::Commands::Moo { message }) => {
            let mut custom_args = args.clone();
            if custom_args.cow.is_none() {
                custom_args.cow = Some("default".to_string());
            }
            if custom_args.text.is_none() {
                custom_args.text = Some(if message.is_empty() {
                    "Moo! 🐮".to_string()
                } else {
                    message.join(" ")
                });
            }
            render_subcommand(custom_args)
        }

        // ── vibe ─────────────────────────────────────────────────────
        Some(cli::Commands::Vibe { message }) => {
            let mut custom_args = args.clone();
            if custom_args.effect.is_none() {
                custom_args.effect = Some("pulse".to_string());
            }
            if custom_args.environment.is_none() {
                custom_args.environment = Some("pasture".to_string());
            }
            if custom_args.text.is_none() {
                custom_args.text = Some(if message.is_empty() {
                    "Vibing in the terminal ✨".to_string()
                } else {
                    message.join(" ")
                });
            }
            render_subcommand(custom_args)
        }

        // ── touch-grass ──────────────────────────────────────────────
        Some(cli::Commands::TouchGrass { message }) => {
            let mut custom_args = args.clone();
            if custom_args.environment.is_none() {
                custom_args.environment = Some("pasture".to_string());
            }
            if custom_args.animation.is_none() {
                custom_args.animation = Some("walk".to_string());
            }
            if custom_args.road.is_none() {
                custom_args.road = Some("dirt".to_string());
            }
            if custom_args.text.is_none() {
                custom_args.text = Some(if message.is_empty() {
                    "Go outside and touch some grass! 🌱".to_string()
                } else {
                    message.join(" ")
                });
            }
            render_subcommand(custom_args)
        }

        // ── chad ─────────────────────────────────────────────────────
        Some(cli::Commands::Chad { message }) => {
            let mut custom_args = args.clone();
            if custom_args.eyes.is_none() {
                custom_args.eyes = Some("==".to_string());
            }
            if custom_args.tongue.is_none() {
                custom_args.tongue = Some("U".to_string());
            }
            if custom_args.effect.is_none() {
                custom_args.effect = Some("pulse".to_string());
            }
            if custom_args.text.is_none() {
                custom_args.text = Some(if message.is_empty() {
                    "Average Terminal Enjoyer 🗿".to_string()
                } else {
                    message.join(" ")
                });
            }
            render_subcommand(custom_args)
        }

        // ── zoomies ──────────────────────────────────────────────────
        Some(cli::Commands::Zoomies { message }) => {
            let mut custom_args = args.clone();
            if custom_args.animation.is_none() {
                custom_args.animation = Some("walk".to_string());
            }
            if custom_args.fps.is_none() {
                custom_args.fps = Some(30);
            }
            if custom_args.duration.is_none() {
                custom_args.duration = Some(5);
            }
            if custom_args.text.is_none() {
                custom_args.text = Some(if message.is_empty() {
                    "ZOOMIES! 💨⚡".to_string()
                } else {
                    message.join(" ")
                });
            }
            render_subcommand(custom_args)
        }

        // ── yeet ─────────────────────────────────────────────────────
        Some(cli::Commands::Yeet { message }) => {
            let mut custom_args = args.clone();
            if custom_args.effect.is_none() {
                custom_args.effect = Some("float".to_string());
            }
            if custom_args.fps.is_none() {
                custom_args.fps = Some(24);
            }
            if custom_args.text.is_none() {
                custom_args.text = Some(if message.is_empty() {
                    "YEET! 🚀🌌".to_string()
                } else {
                    message.join(" ")
                });
            }
            render_subcommand(custom_args)
        }

        // ── moonwalk ─────────────────────────────────────────────────
        Some(cli::Commands::Moonwalk { message }) => {
            let mut custom_args = args.clone();
            custom_args.effect = Some("moonwalk".to_string());
            if custom_args.text.is_none() {
                custom_args.text = Some(if message.is_empty() {
                    "Hee-Hee! 🕺🎩".to_string()
                } else {
                    message.join(" ")
                });
            }
            render_subcommand(custom_args)
        }

        // ── ai ───────────────────────────────────────────────────────
        Some(cli::Commands::Ai { sub, prompt }) => {
            let data = match data_dir() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("{PROGRAM}: cannot find data directory: {}", err_text(&e));
                    return ExitCode::from(78);
                }
            };
            if let Some(cli::AiSub::Status) = sub {
                let hw = forgum_platform::neural::probe_neural_hardware();
                println!("\x1b[1;36m━━━ Forgum Neural Dialogue Acceleration Status ━━━\x1b[0m");
                println!(
                    "Backend:         {}",
                    crate::sanitize::terminal_text_single_line(&hw.backend.to_string())
                );
                println!(
                    "Device:          {}",
                    crate::sanitize::terminal_text_single_line(&hw.device_name)
                );
                println!("NPU Detected:    {}", if hw.is_npu { "Yes" } else { "No" });
                println!("Max Batch:       {} tokens", hw.max_batch_tokens);
                println!("Speed Est.:      {:.1} tok/s", hw.estimated_tokens_per_sec);
                println!(
                    "Weights Cap:     {} MB (mmap page-cache)",
                    forgum_platform::neural::MAX_NEURAL_WEIGHTS_BYTES / (1024 * 1024)
                );
                println!(
                    "KV Arena Cap:    {} KB (fixed ring buffer)",
                    forgum_platform::neural::MAX_KV_ARENA_BYTES / 1024
                );
                println!("Memory Safety:   < 100MB RAM Mandate Strictly Enforced");
                return ExitCode::SUCCESS;
            }

            let topic = if !prompt.is_empty() {
                Some(prompt.join(" "))
            } else if let Some(cli::AiSub::Generate { prompt: gen_p }) = sub {
                if !gen_p.is_empty() {
                    Some(gen_p.join(" "))
                } else {
                    None
                }
            } else {
                None
            };

            let cow_name = args.cow.as_deref().unwrap_or("default");
            let engine = forgum_engine::neural_dialogue::NeuralDialogueEngine::new(&data);
            let speech_text = engine.generate_thought(cow_name, topic.as_deref());

            let scene_result = build_scene_config(&args);
            let animated = args.banner
                || scene_result.as_ref().is_ok_and(|s| s.banner)
                || args.background
                || args.effect.is_some()
                || args.animation_type.is_some();
            if animated {
                let mut scene = match scene_result {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("{PROGRAM}: {}", err_text(&e));
                        return ExitCode::from(65);
                    }
                };
                scene.text = speech_text;
                render_subcommand_with_scene(args, scene)
            } else {
                let eyes = args.eyes.as_deref().unwrap_or("oo");
                let tongue = args.tongue.as_deref().unwrap_or(" ");
                let cow_text = cow::load_cow(
                    cow_name,
                    &data,
                    eyes,
                    tongue,
                    if args.think { " " } else { "\\\\" },
                );
                let output = if args.think {
                    cow::compose_thought_scene(&cow_text, &speech_text)
                } else {
                    cow::compose_scene(&cow_text, &speech_text)
                };
                print!("{output}");
                forgum_engine::chime::maybe_chime_greet(args.chime, args.silent);
                ExitCode::SUCCESS
            }
        }

        // ── pack ─────────────────────────────────────────────────────
        Some(cli::Commands::Pack { sub }) => match sub {
            cli::PackSub::Init { name, target_dir } => {
                match forgum_engine::pack_importer::scaffold_pack(&name, target_dir.as_deref()) {
                    Ok(dir) => {
                        let dir_clean =
                            crate::sanitize::terminal_text_single_line(&dir.display().to_string());
                        let name_clean = crate::sanitize::terminal_text_single_line(&name);
                        println!(
                                "\x1b[1;32m✓\x1b[0m Scaffolded mascot pack '{name_clean}' at {dir_clean}"
                            );
                        println!(
                                "  Edit '{name_clean}.cow' and 'manifest.json' then run 'forgum pack verify {name_clean}'"
                            );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!(
                            "{PROGRAM}: pack init: {}",
                            crate::sanitize::terminal_text(&e)
                        );
                        ExitCode::from(1)
                    }
                }
            }
            cli::PackSub::Verify { path } => {
                match forgum_engine::pack_importer::verify_pack_path(&path) {
                    Ok(manifest) => {
                        // E-01: pack metadata is untrusted JSON - sanitize every
                        // string field before it reaches the terminal.
                        let pack_id = crate::sanitize::terminal_text_single_line(&manifest.pack_id);
                        let author = crate::sanitize::terminal_text_single_line(&manifest.author);
                        let version = crate::sanitize::terminal_text_single_line(&manifest.version);
                        let signature =
                            crate::sanitize::terminal_text_single_line(&manifest.dna_signature);
                        println!("\x1b[1;32m✓\x1b[0m 6-Stage Security & Integrity Verification PASSED for '{pack_id}'");
                        println!("  Author:     {author}");
                        println!("  Version:    {version}");
                        println!("  Habitat:    {:?}", manifest.habitat);
                        println!("  Base Anim:  {:?}", manifest.base_anim);
                        println!("  Palette:    {:?}", manifest.palette_hex);
                        println!("  Signature:  {signature}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!(
                            "\x1b[1;31m✗\x1b[0m Pack verification failed: {}",
                            err_text(&e)
                        );
                        ExitCode::from(1)
                    }
                }
            }
            cli::PackSub::Import { path } => {
                match forgum_engine::pack_importer::import_mascot_pack_file(&path) {
                    Ok(dest) => {
                        println!(
                            "\x1b[1;32m✓\x1b[0m Successfully imported mascot pack to {}",
                            crate::sanitize::terminal_text(&dest.display().to_string())
                        );
                        println!(
                            "  You can now use it via: forgum --cow {}",
                            crate::sanitize::terminal_text_single_line(
                                path.file_name().and_then(|s| s.to_str()).unwrap_or("name")
                            )
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("{PROGRAM}: pack import: {}", err_text(&e));
                        ExitCode::from(1)
                    }
                }
            }
            cli::PackSub::Export { name, output } => {
                match forgum_engine::pack_importer::export_mascot_pack(&name, output.as_deref()) {
                    Ok(dest) => {
                        println!(
                            "\x1b[1;32m✓\x1b[0m Successfully exported mascot pack '{}' to {}",
                            crate::sanitize::terminal_text_single_line(&name),
                            crate::sanitize::terminal_text(&dest.display().to_string())
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!(
                            "{PROGRAM}: pack export: {}",
                            crate::sanitize::terminal_text(&e)
                        );
                        ExitCode::from(1)
                    }
                }
            }
            cli::PackSub::List => {
                let packs = forgum_engine::pack_importer::list_installed_packs();
                if packs.is_empty() {
                    println!("No custom mascot packs currently installed.");
                    println!("Run 'forgum pack init <name>' to create one.");
                } else {
                    println!(
                        "\x1b[1;36mInstalled Mascot Packs ({} total):\x1b[0m",
                        packs.len()
                    );
                    for p in &packs {
                        println!(
                            "  • \x1b[1;32m{}\x1b[0m v{} by {} ({:?})",
                            crate::sanitize::terminal_text_single_line(&p.pack_id),
                            crate::sanitize::terminal_text_single_line(&p.version),
                            crate::sanitize::terminal_text_single_line(&p.author),
                            p.habitat
                        );
                    }
                }
                ExitCode::SUCCESS
            }
            cli::PackSub::Remove { name } => {
                match forgum_engine::pack_importer::remove_installed_pack(&name) {
                    Ok(()) => {
                        println!(
                            "\x1b[1;32m✓\x1b[0m Successfully removed mascot pack '{}'",
                            crate::sanitize::terminal_text_single_line(&name)
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("{PROGRAM}: pack remove: {}", err_text(&e));
                        ExitCode::from(1)
                    }
                }
            }
        },

        // ── version ──────────────────────────────────────────────────
        Some(cli::Commands::Version) => {
            println!("forgum {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }

        _ => render_subcommand(args),
    };
    maybe_notify_update(&notify_args, suppress_update_notice);
    code
}

fn maybe_notify_update(args: &cli::Args, suppress_for_command: bool) {
    if suppress_for_command {
        return;
    }
    use std::io::IsTerminal;
    if !std::io::stdout().is_terminal() {
        return;
    }

    if args.no_check_updates {
        return;
    }

    if std::env::var_os("FORGUM_NO_UPDATE_CHECK").is_some() {
        return;
    }

    let cfg = build_scene_config(args).unwrap_or_default();
    if !cfg.check_updates {
        return;
    }

    if args.background && args.duration.unwrap_or(0) == 0 {
        return;
    }

    if args.internal_daemon_runner {
        return;
    }

    let receipt = forgum_platform::read_receipt().unwrap_or(None);
    let channel = receipt
        .as_ref()
        .map(|r| r.channel)
        .unwrap_or(forgum_platform::ReleaseChannel::Stable);

    // If cache is missing or older than 24h, trigger silent background worker
    if forgum_platform::should_spawn_background_check(channel) {
        forgum_platform::spawn_background_update_check(channel);
    }

    // If cache contains a newer upstream version, alert user
    if let Some(notice) = forgum_platform::check_for_updates_cached(channel, false) {
        print!("{}", forgum_platform::format_update_notice_box(&notice));
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
}

struct PaneGuard {
    session_id: String,
    _server: Option<forgum_engine::control_socket::ControlServer>,
}

impl PaneGuard {
    /// Register an instance (foreground/banner/background) so that any second invocation
    /// on the same pane sees this PID and refuses to render. Starts a control socket server
    /// so live commands (like `forgum think` or `forgum stop`) can reach it.
    fn acquire(
        session_id: &str,
        pid: u32,
    ) -> (
        Self,
        Option<crossbeam_channel::Receiver<crate::control_socket::ControlCmd>>,
    ) {
        let socket_path = forgum_platform::control_socket_path(session_id);
        let (server, cmd_rx) =
            match forgum_engine::control_socket::ControlServer::start(socket_path.clone()) {
                Ok((srv, rx)) => (Some(srv), Some(rx)),
                Err(_) => (None, None),
            };
        let sock_str = if server.is_some() {
            socket_path.to_string_lossy().to_string()
        } else {
            String::new()
        };
        let state_path = forgum_platform::daemon_state_path(session_id);
        let state = daemon::DaemonState {
            pid,
            ob_y1: 0,
            cols: forgum_platform::terminal_size().0,
            socket_path: sock_str,
            started_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| format!("{}Z", d.as_secs()))
                .unwrap_or_else(|_| "unknown".into()),
        };
        let _ = state.write(&state_path);
        if let Ok(rt) = forgum_platform::runtime_dir() {
            let _ = state.write(&rt.join("daemon.json"));
        }
        (
            Self {
                session_id: session_id.to_string(),
                _server: server,
            },
            cmd_rx,
        )
    }
}

impl Drop for PaneGuard {
    fn drop(&mut self) {
        daemon::cleanup_daemon_state(&self.session_id);
    }
}

fn handle_status_command(args: &cli::Args) -> ExitCode {
    let version = env!("CARGO_PKG_VERSION");
    let source = forgum_platform::detect_installation_source();
    let detected_cfg = forgum_platform::detect_config_file(args.config.as_deref());
    let (config_path_display, config_fmt_display) = match &detected_cfg {
        Ok((p, fmt)) => (
            crate::sanitize::terminal_text_single_line(&p.display().to_string()),
            crate::sanitize::terminal_text_single_line(fmt.display_name()),
        ),
        Err(e) => (
            format!(
                "None ({})",
                crate::sanitize::terminal_text_single_line(&e.to_string())
            ),
            "None".to_string(),
        ),
    };

    let cfg = build_scene_config(args).unwrap_or_default();

    let session_id = forgum_platform::detect_session_id();
    let state_path = forgum_platform::daemon_state_path(&session_id);
    let daemon_status = if state_path.exists() {
        if let Ok(st) = daemon::DaemonState::read(&state_path) {
            if st.is_alive() {
                format!(
                    "\x1b[1;32mActive\x1b[0m (PID {}, socket: '{}')",
                    st.pid,
                    if st.socket_path.is_empty() {
                        "foreground".to_string()
                    } else {
                        crate::sanitize::terminal_text_single_line(&st.socket_path)
                    }
                )
            } else {
                "\x1b[1;33mIdle\x1b[0m (previous session terminated)".to_string()
            }
        } else {
            "\x1b[1;33mIdle\x1b[0m".to_string()
        }
    } else {
        "\x1b[1;33mIdle\x1b[0m (0 running on current pane)".to_string()
    };

    let is_tty = crossterm::tty::IsTty::is_tty(&std::io::stdout());
    let (c_bold, c_cyan, c_green, c_yellow, c_magenta, c_reset) = if is_tty {
        (
            "\x1b[1m",
            "\x1b[1;36m",
            "\x1b[1;32m",
            "\x1b[1;33m",
            "\x1b[1;35m",
            "\x1b[0m",
        )
    } else {
        ("", "", "", "", "", "")
    };

    println!("{c_cyan}=============================================================================={c_reset}");
    println!("{c_bold}forgum status — Engine v{version}{c_reset}");
    println!("{c_cyan}=============================================================================={c_reset}\n");

    let receipt = forgum_platform::read_receipt().unwrap_or(None);
    let channel = receipt
        .as_ref()
        .map(|r| r.channel)
        .unwrap_or(forgum_platform::ReleaseChannel::Stable);
    let shadows = forgum_platform::detect_shadow_installations();

    // 1. Release & Update Subsystem (Channel & Status)
    println!("{c_cyan}## Updates & Release Subsystem (Channel & Status){c_reset}");
    println!("  • Current Version:  {c_green}v{version}{c_reset} (installed)");
    println!("  • Install Source:   {c_bold}{}{c_reset}", source.name());
    println!(
        "  • Release Channel:  {c_green}{c_bold}{}{c_reset}",
        channel.display_name()
    );
    let channel_url = match channel {
        forgum_platform::ReleaseChannel::Stable => {
            "GitHub Releases (https://github.com/HKDevLoops/Forgum/releases/latest)"
        }
        forgum_platform::ReleaseChannel::Alpha => {
            "GitHub Alpha (https://github.com/HKDevLoops/Forgum/releases/tag/alpha)"
        }
        forgum_platform::ReleaseChannel::Nightly => {
            "GitHub Nightly (https://github.com/HKDevLoops/Forgum/releases/tag/nightly)"
        }
        forgum_platform::ReleaseChannel::Dev => "Local Development Build",
    };
    println!("  • Update Stream:    {channel_url}");
    let update_notice = forgum_platform::check_for_updates_cached(channel, false);
    if let Some(notice) = update_notice {
        println!(
            "  • Update Status:    {c_yellow}⚠️  v{} available{c_reset} (Run `forgum update` to upgrade)",
            crate::sanitize::terminal_text_single_line(&notice.latest_version)
        );
    } else {
        println!("  • Update Status:    {c_green}✓ Up to date (v{version}){c_reset}");
    }
    let method_pref = cfg
        .update_method
        .as_deref()
        .unwrap_or("prompt (ask each time)");
    println!("  • Update Method:    {c_bold}{method_pref}{c_reset}");
    println!(
        "  • Update Check:     `forgum update --check` (or `{}`)",
        source.check_command()
    );
    println!(
        "  • Upgrade Command:  `forgum update` (or `{}`)",
        source.update_command()
    );

    let inactive_shadows: Vec<_> = shadows.iter().filter(|s| !s.is_active).collect();
    if inactive_shadows.is_empty() {
        println!(
            "  • Shadow Binaries:  {c_green}✓ Clean (0 shadow installations detected){c_reset}\n"
        );
    } else {
        println!(
            "  • Shadow Binaries:  {c_yellow}⚠️ Detected {} shadow installation(s):{c_reset}",
            inactive_shadows.len()
        );
        for s in &shadows {
            println!("      {}", s.display_line());
        }
        println!();
    }

    // 2. Active User Configurations
    println!("{c_cyan}## Active User Configurations{c_reset}");
    println!("  • Config File:      {c_bold}{config_path_display}{c_reset} ({config_fmt_display})");
    println!(
        "  • Mascot (cow):     {c_yellow}'{}'{c_reset}",
        crate::sanitize::terminal_text_single_line(&cfg.cow)
    );
    println!(
        "  • Animation Effect: {c_yellow}'{}'{c_reset}",
        crate::sanitize::terminal_text_single_line(&cfg.effect)
    );
    println!("  • Target FPS:       {c_bold}{}{c_reset}", cfg.fps);
    println!(
        "  • Color Mode:       {c_yellow}'{}'{c_reset}{}",
        crate::sanitize::terminal_text_single_line(&cfg.color_mode),
        if let Some(ref pal) = cfg.palette {
            format!(
                " (palette: {})",
                crate::sanitize::terminal_text_single_line(pal)
            )
        } else {
            String::new()
        }
    );
    println!(
        "  • Shell Attach:     {c_yellow}'{}'{c_reset}",
        crate::sanitize::terminal_text_single_line(&cfg.shell_attach_mode)
    );
    println!(
        "  • Auto on Prompt:   {c_bold}{}{c_reset}",
        cfg.auto_render_on_prompt
    );
    println!(
        "  • Duration:         {c_bold}{}s{c_reset} (0 = permanent / persistent)",
        cfg.duration
    );
    println!(
        "  • Space Split:      split_scroll={}, ratio={}, reserve_rows={}",
        cfg.split_scroll,
        cfg.split_ratio
            .map(|r| format!("{:.2}", r))
            .unwrap_or_else(|| "auto".into()),
        cfg.reserve_rows
            .map(|r| r.to_string())
            .unwrap_or_else(|| "auto".into())
    );
    if let Some(ref env) = cfg.environment {
        println!(
            "  • Environment:      {c_yellow}'{}'{c_reset}",
            crate::sanitize::terminal_text_single_line(env)
        );
    }
    if let Some(ref rd) = cfg.road {
        println!(
            "  • Road Texture:     {c_yellow}'{}'{c_reset}",
            crate::sanitize::terminal_text_single_line(rd)
        );
    }
    if let Some(ref mtn) = cfg.mountain {
        println!(
            "  • Mountain Range:   {c_yellow}'{}'{c_reset}",
            crate::sanitize::terminal_text_single_line(mtn)
        );
    }
    let accel_mode_str = cfg.accel_mode.as_deref().unwrap_or("auto");
    let (accel_device, accel_info) = forgum_platform::resolve_acceleration(
        forgum_platform::gpu::AccelerationMode::parse(accel_mode_str),
    );
    let accel_badge = match accel_device {
        forgum_platform::gpu::GpuDeviceType::Dedicated => {
            format!("{c_green}⚡ Dedicated GPU{c_reset}")
        }
        forgum_platform::gpu::GpuDeviceType::Integrated => {
            format!("{c_cyan}🔋 Integrated APU{c_reset}")
        }
        forgum_platform::gpu::GpuDeviceType::Npu => {
            format!("{c_magenta}🧠 Neural NPU{c_reset}")
        }
        forgum_platform::gpu::GpuDeviceType::Cpu => format!("{c_yellow}💻 CPU Compute{c_reset}"),
    };
    let dev_name = accel_info
        .as_ref()
        .map(|d| d.name.as_str())
        .unwrap_or("CPU Native Kernel");
    println!(
        "  • Hardware Accel:   {accel_badge} ({}, policy: '{}')",
        crate::sanitize::terminal_text_single_line(dev_name),
        crate::sanitize::terminal_text_single_line(accel_mode_str)
    );
    let random_display = match &cfg.random {
        Some(forgum_platform::protocol::RandomSetting::Bool(true)) => {
            format!("{c_green}all (universally active on startup){c_reset}")
        }
        Some(forgum_platform::protocol::RandomSetting::Bool(false)) => {
            format!("{c_yellow}disabled{c_reset}")
        }
        Some(forgum_platform::protocol::RandomSetting::String(s)) => {
            format!(
                "{c_green}'{}'{c_reset}",
                crate::sanitize::terminal_text_single_line(s)
            )
        }
        Some(forgum_platform::protocol::RandomSetting::List(l)) => {
            let joined = l
                .iter()
                .map(|i| crate::sanitize::terminal_text_single_line(i))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{c_green}'{joined}'{c_reset}")
        }
        None => format!("{c_yellow}disabled (default){c_reset}"),
    };
    println!("  • Random Mode:      {random_display}");
    println!("  • Daemon Session:   {daemon_status}\n");

    // 3. What's New in this Release
    println!("{c_cyan}## What's New in this Release (v{version}){c_reset}");
    println!("  {c_green}• 🎲 First-Class RANDOM Property:{c_reset} Universally randomizes mascots, scenery biomes, effects, static/dynamic animations, and thoughts on startup.");
    println!("  {c_green}• 🛡️  Single-Instance Pane Guard:{c_reset} Eliminates overlapping animation renders on the same pane; forwards thoughts and commands live via IPC.");
    println!("  {c_green}• ⚡ Universal IPC Control Socket:{c_reset} Foreground, banner, and background modes listen on control sockets for live thought hotswapping.");
    println!("  {c_green}• 🌿 True Kinematic Bobbing:{c_reset} Physical sinusoidal floating/flying kinematics for aerial creatures with anchored speech bubbles.");
    println!("  {c_green}• 🎨 Native TrueColor Detection:{c_reset} Automatic 16.7M 24-bit RGB TrueColor palette activation on Windows Terminal, WezTerm, and modern emulators.");
    println!("  {c_green}• 📐 Clean Space & Margin Reset:{c_reset} DECSTBM scroll margins and reserved rows are restored cleanly without erasing terminal history.");
    println!("  {c_green}• 🚀 <100MB RAM Nature Math:{c_reset} Zero-allocation procedural mountain, tree, and road rendering running strictly on pre-allocated framebuffers.");
    println!("{c_cyan}=============================================================================={c_reset}");

    ExitCode::SUCCESS
}

fn handle_channel_command(action: Option<&str>, name: Option<&str>) -> ExitCode {
    let receipt = forgum_platform::read_receipt().unwrap_or(None);
    let current_channel = receipt
        .as_ref()
        .map(|r| r.channel)
        .unwrap_or(forgum_platform::ReleaseChannel::Stable);
    let source = forgum_platform::detect_installation_source();

    let target_str = match action {
        None | Some("list") | Some("status") => {
            println!("\x1b[1;36m━━━ Forgum Release Channels ━━━\x1b[0m");
            println!(
                "Active Channel:   \x1b[1;32m{}\x1b[0m",
                current_channel.display_name()
            );
            println!("Install Source:   \x1b[1m{}\x1b[0m", source.name());
            println!("Active Version:   v{}", env!("CARGO_PKG_VERSION"));
            if let Some(r) = receipt {
                println!(
                    "Receipt Location: {}",
                    forgum_platform::Receipt::file_path()
                        .map(|p| path_text(&p))
                        .unwrap_or_else(|_| "unknown".to_string())
                );
                println!("Receipt Binary:   {}", path_text(&r.bin_path));
            }
            println!("\nAvailable Channels:");
            for ch in forgum_platform::ReleaseChannel::ALL {
                let marker = if *ch == current_channel {
                    " \x1b[1;32m●\x1b[0m"
                } else {
                    "  "
                };
                println!(
                    "{marker} \x1b[1m{:<8}\x1b[0m — {}",
                    ch.as_str(),
                    ch.description()
                );
            }
            println!("\nUsage:");
            println!("  forgum channel switch <stable|alpha|nightly|dev>");
            println!("  forgum update --channel <stable|alpha|nightly|dev>");

            let shadows = forgum_platform::detect_shadow_installations();
            let inactive: Vec<_> = shadows.iter().filter(|s| !s.is_active).collect();
            if !inactive.is_empty() {
                println!("\n\x1b[1;33m⚠️  Shadow Installations Detected:\x1b[0m");
                for s in &shadows {
                    println!("  {}", s.display_line());
                }
            }

            return ExitCode::SUCCESS;
        }
        Some("get") => {
            println!("{}", current_channel.as_str());
            return ExitCode::SUCCESS;
        }
        Some("set") | Some("switch") => name,
        other => other,
    };

    let Some(target) = target_str else {
        eprintln!("usage: forgum channel switch <stable|alpha|nightly|dev>");
        return ExitCode::from(1);
    };

    let target_channel = match target.parse::<forgum_platform::ReleaseChannel>() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{PROGRAM}: {}", err_text(&e));
            return ExitCode::from(1);
        }
    };

    match forgum_platform::record_receipt(target_channel, Some(source)) {
        Ok(_) => {
            println!(
                "\x1b[1;32m✓\x1b[0m Successfully switched release channel to: \x1b[1m{}\x1b[0m",
                target_channel.display_name()
            );
            println!(
                "  Updated receipt at: {}",
                forgum_platform::Receipt::file_path()
                    .map(|p| path_text(&p))
                    .unwrap_or_default()
            );
            println!("  Future `forgum update` calls will synchronize against this stream.");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{PROGRAM}: failed to save receipt: {}", err_text(&e));
            ExitCode::from(1)
        }
    }
}

fn prompt_completions_update_after_upgrade() {
    let mut cmd = forgum_engine::cli::Cli::command();
    let _ = forgum_engine::completions::interactive_update_completions(&mut cmd, false);
}

fn handle_update_command(
    check: bool,
    channel_flag: Option<&str>,
    method_flag: Option<&str>,
    non_interactive: bool,
    background_worker: bool,
    args: &cli::Args,
) -> ExitCode {
    use std::io::IsTerminal;

    // Background worker spawned detached: silently refresh cache and exit
    if background_worker {
        let receipt = forgum_platform::read_receipt().unwrap_or(None);
        let channel = receipt
            .as_ref()
            .map(|r| r.channel)
            .unwrap_or(forgum_platform::ReleaseChannel::Stable);
        let _ = forgum_platform::check_for_updates_cached(channel, true);
        return ExitCode::SUCCESS;
    }

    if let Some(ch_str) = channel_flag {
        match ch_str.parse::<forgum_platform::ReleaseChannel>() {
            Ok(c) => {
                let _ = forgum_platform::record_receipt(c, None);
                println!(
                    "Active channel switched to: \x1b[1;32m{}\x1b[0m",
                    c.display_name()
                );
            }
            Err(e) => {
                eprintln!("{PROGRAM}: {}", err_text(&e));
                return ExitCode::from(1);
            }
        }
    }

    let receipt = forgum_platform::read_receipt().unwrap_or(None);
    let channel = receipt
        .as_ref()
        .map(|r| r.channel)
        .unwrap_or(forgum_platform::ReleaseChannel::Stable);
    let source = forgum_platform::detect_installation_source();
    let cfg = build_scene_config(args).unwrap_or_default();

    let shadows = forgum_platform::detect_shadow_installations();
    let conflicts: Vec<_> = shadows.iter().filter(|s| !s.is_active).collect();
    if !conflicts.is_empty() {
        println!(
            "\x1b[1;33m⚠️  Warning: Multiple Forgum installations detected across package managers:\x1b[0m"
        );
        for s in &shadows {
            println!("    {}", s.display_line());
        }
        println!(
            "  \x1b[90m(Suggestion: Remove duplicate versions to avoid PATH ambiguity)\x1b[0m\n"
        );
    }

    println!("\x1b[1;36m━━━ Forgum Auto-Update ━━━\x1b[0m");
    println!("Installed via:    \x1b[1;32m{}\x1b[0m", source.name());
    println!(
        "Release Channel:  \x1b[1;33m{}\x1b[0m",
        channel.display_name()
    );

    let local_ver = env!("CARGO_PKG_VERSION").trim_start_matches('v');
    print!(
        "Checking latest version on channel \x1b[1;33m{}\x1b[0m... ",
        channel.display_name()
    );
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let (has_update, _clean_remote) = match forgum_platform::fetch_remote_channel_version(channel) {
        Ok(remote_ver) => {
            let clean_remote = crate::sanitize::terminal_text(remote_ver.trim_start_matches('v'));
            println!("\x1b[1;32mv{}\x1b[0m", clean_remote);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let update_available = forgum_platform::is_newer_version(local_ver, &clean_remote);
            let cache = forgum_platform::UpdateCheckCache {
                last_checked: now,
                latest_version: clean_remote.clone(),
                channel,
            };
            let _ = forgum_platform::write_update_cache(&cache);

            if !update_available {
                if local_ver == clean_remote {
                    println!(
                        "\n\x1b[1;32m✓ Already on latest version of Forgum (v{local_ver}) on channel '{}'.\x1b[0m\n\
                         \x1b[1;36m{}\x1b[0m\n",
                        channel.as_str(),
                        forgum_platform::get_funky_latest_version_quote()
                    );
                } else {
                    println!(
                        "\n\x1b[1;32m✓ Running ahead-of-upstream build of Forgum (v{local_ver} >= upstream v{clean_remote}) on channel '{}'.\x1b[0m\n\
                         \x1b[1;36m{}\x1b[0m\n",
                        channel.as_str(),
                        forgum_platform::get_funky_latest_version_quote()
                    );
                }
            } else {
                println!(
                    "  • Installed:  \x1b[1;33mv{local_ver}\x1b[0m\n\
                     • Upstream:   \x1b[1;32mv{clean_remote}\x1b[0m (Update available!)\n"
                );
            }
            (update_available, clean_remote)
        }
        Err(e) => {
            println!("\x1b[90m(online check note: {})\x1b[0m\n", err_text(&e));
            (false, String::new())
        }
    };

    if check {
        if has_update {
            println!("Run `forgum update` to upgrade.");
        }
        return ExitCode::SUCCESS;
    }

    let mut git_status_opt = forgum_platform::detect_git_status(channel);
    let in_git_repo = git_status_opt.is_some();

    // Resolve update method / package manager
    let chosen_pm = if let Some(m) = method_flag {
        match forgum_platform::PackageManager::from_str_loose(m) {
            Some(pm) => pm,
            None => {
                eprintln!(
                    "{PROGRAM}: unknown update method '{}'.\n\
                     Supported methods: zypper, scoop, winget, homebrew, apt, dnf, pacman, cargo, standalone, etc.",
                    crate::sanitize::terminal_text_single_line(m)
                );
                return ExitCode::from(1);
            }
        }
    } else if non_interactive || !std::io::stdin().is_terminal() {
        let configured = cfg.update_method.as_deref().unwrap_or("prompt");
        if configured.eq_ignore_ascii_case("auto") {
            source
        } else if let Some(pm) = forgum_platform::PackageManager::from_str_loose(configured) {
            pm
        } else if in_git_repo {
            // In non-interactive git workspace with no configured PM, perform git update
            if let Some(ref mut git_status) = git_status_opt {
                println!(
                    "\x1b[1;36m━━━ Git Workspace (Non-Interactive Contributor Mode) ━━━\x1b[0m"
                );
                match forgum_platform::execute_git_update(git_status) {
                    Ok(msg) => {
                        println!("{}", crate::sanitize::terminal_text(&msg));
                        return ExitCode::SUCCESS;
                    }
                    Err(e) => {
                        eprintln!("\x1b[1;31m✗ Git update failed:\x1b[0m {}", err_text(&e));
                        return ExitCode::from(1);
                    }
                }
            }
            source
        } else {
            source
        }
    } else {
        // Interactive terminal: always show the selection menu!
        match forgum_platform::select_update_action_interactive(source, in_git_repo) {
            Ok(forgum_platform::UpdateActionChoice::Cancel) => {
                println!("\x1b[90mUpdate cancelled.\x1b[0m\n");
                return ExitCode::SUCCESS;
            }
            Ok(forgum_platform::UpdateActionChoice::Git) => {
                if let Some(ref mut git_status) = git_status_opt {
                    println!(
                        "\n\x1b[1;36m>> Pulling latest commits from origin/{}...\x1b[0m",
                        crate::sanitize::terminal_text(&git_status.remote_branch)
                    );
                    match forgum_platform::execute_git_update(git_status) {
                        Ok(msg) => {
                            println!("{}", crate::sanitize::terminal_text(&msg));
                            println!("\n\x1b[1;32m✓ Git update and rebuild completed successfully.\x1b[0m");
                            prompt_completions_update_after_upgrade();
                            return ExitCode::SUCCESS;
                        }
                        Err(e) => {
                            eprintln!("\x1b[1;31m✗ Git update failed:\x1b[0m {}", err_text(&e));
                            return ExitCode::from(1);
                        }
                    }
                } else {
                    eprintln!("{PROGRAM}: not inside a git repository.");
                    return ExitCode::from(1);
                }
            }
            Ok(forgum_platform::UpdateActionChoice::PackageManager(pm)) => pm,
            Err(e) => {
                eprintln!(
                    "\x1b[90m(selection error: {}, defaulting to {})\x1b[0m",
                    err_text(&e),
                    source.name()
                );
                source
            }
        }
    };

    println!("\x1b[1;36m━━━ Forgum Auto-Update ━━━\x1b[0m");
    println!("Update Method:   \x1b[1;32m{}\x1b[0m", chosen_pm.name());
    println!(
        "Release Channel: \x1b[1;33m{}\x1b[0m",
        channel.display_name()
    );
    println!("Command:         `{}`\n", chosen_pm.update_command());

    let local_ver = env!("CARGO_PKG_VERSION").trim_start_matches('v');
    print!(
        "Checking latest version on channel \x1b[1;33m{}\x1b[0m... ",
        channel.display_name()
    );
    let _ = std::io::Write::flush(&mut std::io::stdout());

    match forgum_platform::fetch_remote_channel_version(channel) {
        Ok(remote_ver) => {
            let clean_remote = crate::sanitize::terminal_text(remote_ver.trim_start_matches('v'));
            println!("\x1b[1;32mv{}\x1b[0m", clean_remote);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let has_update = forgum_platform::is_newer_version(local_ver, &clean_remote);
            let cache = forgum_platform::UpdateCheckCache {
                last_checked: now,
                latest_version: clean_remote.to_string(),
                channel,
            };
            let _ = forgum_platform::write_update_cache(&cache);

            if !has_update {
                println!(
                    "\n\x1b[1;32m✓ Already on latest version of Forgum (v{local_ver}) on channel '{}'.\x1b[0m\n\
                     \x1b[1;36m{}\x1b[0m\n",
                    channel.as_str(),
                    forgum_platform::get_funky_latest_version_quote()
                );
                return ExitCode::SUCCESS;
            } else {
                println!(
                    "  • Installed:  \x1b[1;33mv{local_ver}\x1b[0m\n\
                     • Upstream:   \x1b[1;32mv{clean_remote}\x1b[0m (Proceeding with update...)\n"
                );
            }
        }
        Err(e) => {
            println!("\x1b[90m(online check note: {})\x1b[0m\n", err_text(&e));
        }
    }

    if chosen_pm == forgum_platform::PackageManager::DirectBinary {
        if let Ok(cur_exe) = std::env::current_exe() {
            if let Some(parent) = cur_exe.parent() {
                let test_probe = parent.join(format!(".forgum_write_probe_{}", std::process::id()));
                let is_writable = std::fs::write(&test_probe, b"")
                    .map(|_| {
                        let _ = std::fs::remove_file(&test_probe);
                        true
                    })
                    .unwrap_or(false);

                if !is_writable {
                    println!(
                        "\x1b[1;33m⚠️  Notice: Active binary directory ({}) is not writable by current user.\x1b[0m\n\
                         \x1b[90m(If update fails with permission denied, rerun with: sudo forgum update)\x1b[0m\n",
                        parent.display()
                    );
                }
            }
        }

        println!(
            "\x1b[36m>> Executing standalone upgrade via celestial installer script...\x1b[0m"
        );
        match forgum_platform::execute_standalone_update(channel) {
            Ok(msg) => {
                println!(
                    "\n\x1b[1;32m✓ {}\x1b[0m",
                    crate::sanitize::terminal_text(&msg)
                );
                let _ = forgum_platform::clear_update_cache();
                prompt_completions_update_after_upgrade();
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!(
                    "\x1b[1;31m✗ Upgrade failed:\x1b[0m {}",
                    crate::sanitize::terminal_text(&err)
                );
                ExitCode::from(1)
            }
        }
    } else {
        match forgum_platform::execute_package_manager_action(chosen_pm, false) {
            Ok(output) => {
                if !output.is_empty() {
                    println!("{}", crate::sanitize::terminal_text(&output));
                }
                println!("\n\x1b[1;32m✓ Update completed successfully.\x1b[0m");
                let _ = forgum_platform::clear_update_cache();
                if let Ok(recon_msg) =
                    forgum_platform::reconcile_package_manager_migration(chosen_pm)
                {
                    println!(
                        "\x1b[36m>> {}\x1b[0m",
                        crate::sanitize::terminal_text(&recon_msg)
                    );
                }
                prompt_completions_update_after_upgrade();
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!(
                    "\x1b[1;33m⚠️  Package manager update (`{}`) failed: {}\x1b[0m",
                    chosen_pm.name(),
                    crate::sanitize::terminal_text(&err)
                );
                println!("\x1b[36m>> Automatically falling back to direct celestial binary installation...\x1b[0m\n");
                match forgum_platform::execute_standalone_update(channel) {
                    Ok(msg) => {
                        println!(
                            "\n\x1b[1;32m✓ Standalone fallback update succeeded: {}\x1b[0m",
                            crate::sanitize::terminal_text(&msg)
                        );
                        let _ = forgum_platform::clear_update_cache();
                        prompt_completions_update_after_upgrade();
                        ExitCode::SUCCESS
                    }
                    Err(fallback_err) => {
                        eprintln!(
                            "\n\x1b[1;31m✗ Both package manager and direct binary fallback failed:\x1b[0m\n  • Package manager error: {}\n  • Direct binary fallback error: {}",
                            crate::sanitize::terminal_text(&err),
                            crate::sanitize::terminal_text(&fallback_err)
                        );
                        ExitCode::from(1)
                    }
                }
            }
        }
    }
}

fn handle_prune_command(yes: bool, dry_run: bool) -> ExitCode {
    let shadows = forgum_platform::detect_shadow_installations();
    let active: Vec<_> = shadows.iter().filter(|s| s.is_active).collect();
    let inactive: Vec<_> = shadows.iter().filter(|s| !s.is_active).collect();

    println!("\x1b[1;35m==============================================================================\x1b[0m");
    println!("\x1b[1mforgum prune\x1b[0m — Installation Reconciliation & Duplicate Cleaner");
    println!("\x1b[1;35m==============================================================================\x1b[0m\n");

    if let Some(act) = active.first() {
        println!("\x1b[1;32m[Active Installation]\x1b[0m");
        println!("  • Path:    {}", act.path.display());
        println!("  • Manager: {}", act.source.name());
        println!(
            "  • Version: {}",
            act.version.as_deref().unwrap_or("unknown")
        );
        println!();
    }

    if inactive.is_empty() {
        println!("\x1b[1;32m✓ Single clean installation: No duplicate or shadowed Forgum binaries detected.\x1b[0m\n");
        return ExitCode::SUCCESS;
    }

    println!(
        "\x1b[1;33m⚠️  Detected {} duplicate/shadowed installation(s):\x1b[0m",
        inactive.len()
    );
    for (i, inst) in inactive.iter().enumerate() {
        println!(
            "  [{}] {} ({}, {})",
            i + 1,
            crate::sanitize::terminal_text(&inst.path.display().to_string()),
            inst.source.name(),
            inst.version
                .as_deref()
                .map(|v| format!("v{v}"))
                .unwrap_or_else(|| "unknown".into())
        );
    }
    println!();

    if dry_run {
        println!("\x1b[36m[Dry-run mode] Would prune the following binaries:\x1b[0m");
        for inst in &inactive {
            println!(
                "  • Would remove: {}",
                crate::sanitize::terminal_text(&inst.path.display().to_string())
            );
        }
        println!("\nRun `forgum prune` (or `forgum prune --yes`) to execute removal.\n");
        return ExitCode::SUCCESS;
    }

    let should_prune = if yes {
        true
    } else {
        use std::io::Write;
        print!("\x1b[1;33mPrune all duplicate/shadowed installations now? [y/N]: \x1b[0m");
        let _ = std::io::stdout().flush();
        let mut input = String::new();
        if std::io::stdin().read_line(&mut input).is_ok() {
            let trimmed = input.trim().to_ascii_lowercase();
            trimmed == "y" || trimmed == "yes"
        } else {
            false
        }
    };

    if !should_prune {
        println!(
            "\n\x1b[90mPruning cancelled. You can manually remove shadowed binaries using:\x1b[0m"
        );
        for inst in &inactive {
            println!(
                "  {}",
                crate::sanitize::terminal_text(&inst.manual_removal_command())
            );
        }
        println!();
        return ExitCode::SUCCESS;
    }

    println!("\n\x1b[36m>> Pruning duplicate installations...\x1b[0m");
    let mut any_errors = false;
    for inst in &inactive {
        match forgum_platform::prune_shadow_installation(&inst.path) {
            Ok(msg) => println!(
                "  \x1b[1;32m✓\x1b[0m {}",
                crate::sanitize::terminal_text(&msg)
            ),
            Err(e) => {
                any_errors = true;
                eprintln!(
                    "  \x1b[1;31m✗\x1b[0m Failed to prune '{}': {}",
                    crate::sanitize::terminal_text(&inst.path.display().to_string()),
                    crate::sanitize::terminal_text(&e.to_string())
                );
                println!(
                    "    Manual command: {}",
                    crate::sanitize::terminal_text(&inst.manual_removal_command())
                );
            }
        }
    }

    if any_errors {
        eprintln!("\n\x1b[1;33mSome binaries could not be removed automatically. See manual commands above.\x1b[0m\n");
        ExitCode::from(1)
    } else {
        println!("\n\x1b[1;32m✓ All duplicate installations pruned successfully. Your system is now clean.\x1b[0m\n");
        ExitCode::SUCCESS
    }
}

fn handle_stop_command(all: bool, force: bool) -> ExitCode {
    let mut stopped_count = 0;
    let mut known_pids = std::collections::HashSet::new();

    // 1. Session and runtime daemon state discovery
    let session_id = forgum_platform::detect_session_id();
    let session_path = forgum_platform::daemon_state_path(&session_id);
    let mut max_ob_y1: u16 = 0;

    let mut state_paths = Vec::new();
    if session_path.exists() {
        state_paths.push(session_path.clone());
    }

    for rt in forgum_platform::candidate_runtime_dirs() {
        let generic = rt.join("daemon.json");
        if generic.exists() && !state_paths.contains(&generic) {
            state_paths.push(generic);
        }

        let specific = rt.join(format!("daemon-{session_id}.json"));
        if specific.exists() && !state_paths.contains(&specific) {
            state_paths.push(specific);
        }

        if all || state_paths.is_empty() {
            if let Ok(entries) = std::fs::read_dir(&rt) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let file_name = entry.file_name();
                    let name_str = file_name.to_string_lossy();
                    if name_str.starts_with("daemon-")
                        && name_str.ends_with(".json")
                        && !state_paths.contains(&path)
                    {
                        state_paths.push(path);
                    }
                }
            }
        }
    }

    for path in &state_paths {
        if let Ok(state) = daemon::DaemonState::read(path) {
            if state.ob_y1 > max_ob_y1 {
                max_ob_y1 = state.ob_y1;
            }
            known_pids.insert(state.pid);
            if state.is_alive() {
                if !force {
                    let _ = crate::herd::send_command(&state.socket_path, r#"{"cmd":"STOP"}"#);
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
                if force || state.is_alive() {
                    if forgum_platform::kill_process(state.pid) {
                        stopped_count += 1;
                    }
                } else {
                    stopped_count += 1;
                }
            }
        }
        let _ = std::fs::remove_file(path);
    }

    // Clean daemon state for current session
    daemon::cleanup_daemon_state(&session_id);

    // 2. Scan OS process table for any unlisted / orphaned forgum processes (only when --all requested)
    if all {
        let unlisted = forgum_platform::find_forgum_pids();
        for pid in unlisted {
            if !known_pids.contains(&pid) && forgum_platform::kill_process(pid) {
                stopped_count += 1;
            }
        }
    }

    // Clean up any remaining socket or state files in runtime directory
    for rt in forgum_platform::candidate_runtime_dirs() {
        if let Ok(entries) = std::fs::read_dir(&rt) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with("daemon")
                    || name_str.ends_with(".sock")
                    || name_str.ends_with(".pipe")
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }

    // 3. Complete space reservation and terminal margins reset
    let mut clean_buf = Vec::new();
    // Unconditionally reset DECSTBM scroll margins, origin mode, and DECSLRM
    clean_buf.extend_from_slice(b"\x1b[r\x1b[?6l\x1b[?69l\x1b[0m\x1b[?25h");
    // Clear entire visible screen and home cursor so no old commands are left to be overwritten
    clean_buf.extend_from_slice(b"\x1b[2J\x1b[1;1H");
    let _ = std::io::Write::write_all(&mut std::io::stdout(), &clean_buf);
    let _ = std::io::Write::flush(&mut std::io::stdout());

    // Disable raw mode if left active
    let _ = crossterm::terminal::disable_raw_mode();

    if stopped_count > 0 {
        println!("forgum: stopped {stopped_count} running animation(s), terminal margins and space reset.");
    } else {
        println!("forgum: pasture cleared; terminal margins and space reset.");
    }

    ExitCode::SUCCESS
}

fn handle_think_command(mut args: cli::Args, thought: Vec<String>) -> ExitCode {
    let data = match data_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{PROGRAM}: cannot find data directory: {}", err_text(&e));
            return ExitCode::from(78);
        }
    };

    let thought_text = if !thought.is_empty() {
        let joined = thought.join(" ");
        if joined.trim().eq_ignore_ascii_case("random") {
            fortune::random_fortune(&data)
                .unwrap_or_else(|| "The cow that never moos has the most to say.".to_string())
        } else {
            joined
        }
    } else if let Some(ref t) = args.text {
        if t.trim().eq_ignore_ascii_case("random") {
            fortune::random_fortune(&data)
                .unwrap_or_else(|| "The cow that never moos has the most to say.".to_string())
        } else {
            t.clone()
        }
    } else if !crossterm::tty::IsTty::is_tty(&std::io::stdin()) {
        use std::io::Read;
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        let sanitized = forgum_platform::sanitize_and_normalize(&buf);
        let trimmed = sanitized.trim().to_string();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("random") {
            trimmed
        } else {
            fortune::random_fortune(&data)
                .unwrap_or_else(|| "The cow that never moos has the most to say.".to_string())
        }
    } else {
        fortune::random_fortune(&data)
            .unwrap_or_else(|| "The cow that never moos has the most to say.".to_string())
    };

    // 1. Check if an active session daemon is running. If so, forward via IPC to update in-place without duplicate process.
    let session_id = forgum_platform::detect_session_id();
    let state_path = forgum_platform::daemon_state_path(&session_id);
    let mut active_socket: Option<String> = None;

    // Track whether we found a live foreground instance (no IPC socket) vs a live daemon (with socket).
    let mut foreground_alive = false;

    if state_path.exists() {
        if let Ok(state) = daemon::DaemonState::read(&state_path) {
            if state.is_alive() {
                if state.socket_path.is_empty() {
                    // Foreground instance: has no control socket — cannot IPC-forward.
                    foreground_alive = true;
                } else {
                    active_socket = Some(state.socket_path);
                }
            }
        }
    }
    if active_socket.is_none() && !foreground_alive {
        if let Ok(rt) = forgum_platform::runtime_dir() {
            let generic = rt.join("daemon.json");
            if generic.exists() {
                if let Ok(state) = daemon::DaemonState::read(&generic) {
                    if state.is_alive() {
                        if state.socket_path.is_empty() {
                            foreground_alive = true;
                        } else {
                            active_socket = Some(state.socket_path);
                        }
                    }
                }
            }
        }
    }

    if !args.daemon {
        if let Some(socket_path) = active_socket {
            // Live daemon with IPC socket: forward all flags then the thought text.
            if let Some(ref cow) = args.cow {
                let payload = serde_json::json!({"cmd": "COW", "arg": cow}).to_string();
                let _ = crate::herd::send_command(&socket_path, &payload);
            }
            if let Some(ref color) = args.color_mode {
                let payload = serde_json::json!({"cmd": "COLOR", "arg": color}).to_string();
                let _ = crate::herd::send_command(&socket_path, &payload);
            }
            let payload = serde_json::json!({"cmd": "THINK", "arg": thought_text}).to_string();
            if crate::herd::send_command(&socket_path, &payload).is_ok() {
                return ExitCode::SUCCESS;
            }
        }
        if foreground_alive {
            // An instance is already running on this pane: another instance on the same pane must not render or overlap.
            return ExitCode::SUCCESS;
        }
    }

    // 2. Clean up any dead/stale session daemon to prevent visual collisions.
    // (stop_session_daemon_and_reset_margins is safe and no-ops if no daemon was running)
    daemon::stop_session_daemon_and_reset_margins();

    // 3. If --daemon was explicitly requested, stop existing daemon and spawn a new one cleanly.
    if args.daemon {
        args.think = true;
        args.text = Some(thought_text);
        return spawn_daemon_parent(&args);
    }

    // 4. If explicit animation flags were passed (CLI or config banner),
    // run bounded foreground animation.
    let mut scene = match build_scene_config(&args) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{PROGRAM}: {}", err_text(&e));
            return ExitCode::from(65);
        }
    };
    let has_explicit_animation = args.animation.is_some()
        || args.effect.is_some()
        || args.duration.is_some()
        || args.banner
        || scene.banner;

    if has_explicit_animation {
        scene.think = true;
        scene.text = thought_text;
        scene.background = false;
        scene.split_scroll = false;
        if scene.duration == 0 {
            scene.duration = 2; // Bounded burst animation, never hang forever
        }
        return render_subcommand_with_scene(args, scene);
    }

    // 5. Standalone cowthink mode: print static composed thought cow cleanly to stdout.
    // (scene already built above)
    scene.think = true;
    scene.text = thought_text;
    resolve_scene_randomness(&mut scene, &data, &args);

    let thoughts_glyph = " ";
    let cow_text = cow::load_cow(
        &scene.cow,
        &data,
        &scene.eyes,
        &scene.tongue,
        thoughts_glyph,
    );
    let composed = cow::compose_scene_with_mode(&cow_text, &scene.text, true);

    print_colored_scene(
        &composed,
        &scene.cow,
        &scene.color_mode,
        scene.palette.as_deref(),
    );
    ExitCode::SUCCESS
}

fn print_colored_scene(
    composed: &str,
    animal_name: &str,
    color_mode: &str,
    custom_palette: Option<&str>,
) {
    if !crossterm::tty::IsTty::is_tty(&std::io::stdout()) || color_mode == "none" {
        print!("{composed}");
        return;
    }

    let palette_tuples: Vec<(u8, u8, u8)> = if let Some(pal) = custom_palette {
        let hexes: Vec<String> = pal
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        crate::color::parse_palette(&hexes)
    } else {
        crate::color::get_natural_palette(animal_name).to_vec()
    };

    let cow_start_line = forgum_engine::effects::find_cow_start_line(composed);
    let mut out = std::io::stdout().lock();
    use std::io::Write;
    let (term_w, _) = forgum_platform::terminal_size();
    let max_col = if term_w > 0 {
        term_w as usize
    } else {
        usize::MAX
    };

    for (y, line) in composed.lines().enumerate() {
        let is_bubble_line = y < cow_start_line;
        let animal_rel_y = y.saturating_sub(cow_start_line);

        let mut current_fg: Option<crate::framebuffer::Color> = None;

        for (x, ch) in line.chars().enumerate() {
            if x >= max_col {
                break;
            }
            let cell_fg = if is_bubble_line {
                crate::effects::resolve_bubble_line_char_fg(line, x, ch)
            } else {
                crate::effects::resolve_fg_palette_char(
                    color_mode,
                    &palette_tuples,
                    x,
                    animal_rel_y,
                    0.0,
                    crate::framebuffer::Color::WHITE,
                    ch,
                )
            };
            let cell_fg = if let Some(cb) = forgum_platform::get_active_colorblind_mode() {
                let (cr, cg, c_b) = cb.adjust_rgb(cell_fg.r, cell_fg.g, cell_fg.b);
                crate::framebuffer::Color::rgb(cr, cg, c_b)
            } else {
                cell_fg
            };

            if current_fg != Some(cell_fg) {
                current_fg = Some(cell_fg);
                let _ = write!(out, "\x1b[38;2;{};{};{}m", cell_fg.r, cell_fg.g, cell_fg.b);
            }
            let _ = write!(out, "{ch}");
        }
        let _ = writeln!(out, "\x1b[0m");
    }
    let _ = out.flush();
}

fn render_subcommand(args: cli::Args) -> ExitCode {
    // Read scene from --file or stdin (capped to 4 MB per BUG-D4 / BUG-D5).
    // Note: cleanup is false so user-specified input files are never deleted (CWE-377 / CWE-73).
    let scene_input = match forgum_engine::protocol_io::read_scene(args.file.as_deref(), false) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{PROGRAM}: {}", err_text(&e));
            return ExitCode::from(e.exit_code() as u8);
        }
    };

    // Build merged scene (config auto-discovered if --config not given).
    // Note: --file is handled by build_scene_config via config merging.
    let mut scene = match build_scene_config(&args) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{PROGRAM}: {}", err_text(&e));
            return ExitCode::from(65);
        }
    };
    scene = forgum_engine::config::merge(scene_input, scene);
    // `merge` treats an empty cow as "unset" (keep base), which would
    // silently swallow an explicitly empty `--cow=`. Restore it so the
    // resolver's empty-name warning path fires (warn + default cow).
    if args.cow.as_deref() == Some("") {
        scene.cow = String::new();
    }
    render_subcommand_with_scene(args, scene)
}

/// Universally resolve all `RANDOM` parameters: mascot, scenery (environment/road/mountain),
/// fx and animation (including static vs dynamic animations), and fortune thoughts.
///
/// Uses Fibonacci phyllotaxis low-discrepancy mathematics (matching procedural tree spawning in
/// `scenery.rs`) to mathematically guarantee zero repetition and maximum dispersion across consecutive runs.
pub fn resolve_scene_randomness(
    scene: &mut forgum_engine::protocol::SceneConfig,
    data_dir: &std::path::Path,
    explicit_args: &cli::Args,
) {
    let random_setting = scene.random.clone();
    let is_random_enabled = scene.cow.trim().eq_ignore_ascii_case("random")
        || scene
            .environment
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || scene
            .road
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || scene
            .mountain
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || scene
            .animation
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || scene.effect.trim().eq_ignore_ascii_case("random")
        || scene
            .animation_type
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || scene.text.trim().is_empty()
        || scene.text.trim().eq_ignore_ascii_case("random")
        || random_setting.is_some();

    if !is_random_enabled {
        scene.cow = cow::resolve_cow_name(&scene.cow, data_dir);
        return;
    }

    // Sample Fibonacci phyllotaxis low-discrepancy coordinates
    let coords = crate::random_engine::advance_and_sample();

    // ── 1. MASCOT (COW) ──────────────────────────────────────────────────
    let should_randomize_cow = scene.cow.trim().eq_ignore_ascii_case("random")
        || (random_setting
            .as_ref()
            .is_some_and(|r| r.randomizes_mascot())
            && explicit_args.cow.is_none());

    if should_randomize_cow {
        let mut cow_names: Vec<String> = Vec::new();
        let cows_dir = data_dir.join("Cows");
        if let Ok(rd) = std::fs::read_dir(&cows_dir) {
            cow_names.extend(rd.flatten().filter_map(|e| {
                let p = e.path();
                if p.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("cow"))
                {
                    p.file_stem().map(|s| s.to_string_lossy().into_owned())
                } else {
                    None
                }
            }));
        }
        if let Ok(cfg_path) = forgum_platform::config_path() {
            if let Some(custom_dir) = cfg_path.parent().map(|p| p.join("cows")) {
                if let Ok(rd) = std::fs::read_dir(&custom_dir) {
                    cow_names.extend(rd.flatten().filter_map(|e| {
                        let p = e.path();
                        if p.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("cow"))
                        {
                            p.file_stem().map(|s| s.to_string_lossy().into_owned())
                        } else {
                            None
                        }
                    }));
                }
            }
        }
        cow_names.sort();
        cow_names.dedup();
        if let Some(picked) = coords.pick_from_slice(&cow_names, coords.u_mascot) {
            scene.cow = picked.clone();
        } else {
            scene.cow = cow::resolve_cow_name("random", data_dir);
        }

        // Auto-adapt animal profile defaults if user didn't explicitly override them
        let profile = crate::scenery::get_animal_profile(&scene.cow);
        if explicit_args.eyes.is_none() && (scene.eyes.is_empty() || scene.eyes == "oo") {
            scene.eyes = profile.eyes.to_string();
        }
        if explicit_args.tongue.is_none() && (scene.tongue.is_empty() || scene.tongue == "  ") {
            scene.tongue = profile.tongue.to_string();
        }
        if explicit_args.palette.is_none() && scene.palette.is_none() {
            let natural_hexes = crate::color::get_natural_hex_palette(&scene.cow);
            if !natural_hexes.is_empty() {
                scene.palette = Some(natural_hexes.join(","));
            }
        }
        // If scenery was NOT explicitly pinned and NOT separately randomized, default to animal's native biome
        if explicit_args.environment.is_none()
            && scene
                .environment
                .as_deref()
                .is_none_or(|e| e == "default" || e.is_empty())
            && !random_setting
                .as_ref()
                .is_some_and(|r| r.randomizes_scenery())
        {
            scene.environment = Some(profile.environment.as_str().to_string());
            scene.road = Some(profile.road.as_str().to_string());
            scene.mountain = Some(profile.mountain.as_str().to_string());
        }
    } else {
        scene.cow = cow::resolve_cow_name(&scene.cow, data_dir);
    }

    // ── 2. SCENERY (ENVIRONMENT / ROAD / MOUNTAIN) ──────────────────────
    let should_randomize_env = scene
        .environment
        .as_deref()
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || (random_setting
            .as_ref()
            .is_some_and(|r| r.randomizes_scenery())
            && explicit_args.environment.is_none());

    let should_randomize_road = scene
        .road
        .as_deref()
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || (random_setting
            .as_ref()
            .is_some_and(|r| r.randomizes_scenery())
            && explicit_args.road.is_none());

    let should_randomize_mountain = scene
        .mountain
        .as_deref()
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || (random_setting
            .as_ref()
            .is_some_and(|r| r.randomizes_scenery())
            && explicit_args.mountain.is_none());

    if should_randomize_env {
        let env_slice = crate::scenery::EnvironmentStyle::ALL_NON_NONE;
        let picked_env = *coords
            .pick_from_slice(env_slice, coords.u_env)
            .unwrap_or(&crate::scenery::EnvironmentStyle::Pasture);
        scene.environment = Some(picked_env.as_str().to_string());

        // Harmonize road and mountain to the random biome if not explicitly locked or separately randomized
        if !should_randomize_road && explicit_args.road.is_none() && scene.road.is_none() {
            let (dyn_mtn, dyn_road) = crate::scenery::environment_scenery_defaults(picked_env);
            scene.road = Some(dyn_road.as_str().to_string());
            if !should_randomize_mountain
                && explicit_args.mountain.is_none()
                && scene.mountain.is_none()
            {
                scene.mountain = Some(dyn_mtn.as_str().to_string());
            }
        }
    }

    if should_randomize_road {
        let road_slice = crate::scenery::RoadStyle::ALL_NON_NONE;
        let picked_road = *coords
            .pick_from_slice(road_slice, coords.u_road)
            .unwrap_or(&crate::scenery::RoadStyle::Dirt);
        scene.road = Some(picked_road.as_str().to_string());
    }

    if should_randomize_mountain {
        let mtn_slice = crate::scenery::MountainStyle::ALL_NON_NONE;
        let picked_mtn = *coords
            .pick_from_slice(mtn_slice, coords.u_mountain)
            .unwrap_or(&crate::scenery::MountainStyle::Hills);
        scene.mountain = Some(picked_mtn.as_str().to_string());
    }

    // ── 3. FX AND ANIMATIONS (STATIC & DYNAMIC) ─────────────────────────
    let should_randomize_anim = scene
        .animation
        .as_deref()
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || (random_setting.as_ref().is_some_and(|r| r.randomizes_fx())
            && explicit_args.animation.is_none());

    let should_randomize_fx = scene.effect.trim().eq_ignore_ascii_case("random")
        || scene
            .animation_type
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("random"))
        || (random_setting.as_ref().is_some_and(|r| r.randomizes_fx())
            && explicit_args.effect.is_none()
            && explicit_args.animation_type.is_none());

    if should_randomize_anim {
        // Deterministic Fibonacci phyllotaxis static vs dynamic selection
        let is_static = coords.is_static_animation();
        if is_static {
            scene.animation = Some("static".to_string());
            if should_randomize_fx || scene.effect == "default" {
                scene.effect = "static".to_string();
                scene.animation_type = Some("static".to_string());
            }
        } else {
            scene.animation = Some("dynamic".to_string());
            if should_randomize_fx || scene.effect == "default" || scene.effect == "static" {
                let dyn_list = crate::effects::DYNAMIC_ANIMATION_TYPES;
                let picked_dyn = *coords
                    .pick_from_slice(dyn_list, coords.u_effect)
                    .unwrap_or(&"walk");
                scene.effect = picked_dyn.to_string();
                scene.animation_type = Some(picked_dyn.to_string());
            }
        }
    } else if should_randomize_fx {
        let effect_names = crate::effects::ALL_EFFECTS;
        let picked_effect = *coords
            .pick_from_slice(effect_names, coords.u_effect)
            .unwrap_or(&"breathe");
        scene.effect = picked_effect.to_string();
        scene.animation_type = Some(picked_effect.to_string());
        if picked_effect == "static" {
            scene.animation = Some("static".to_string());
        } else {
            scene.animation = Some("dynamic".to_string());
        }
    }

    // Ensure mascots never receive incompatible locomotion from randomness or presets
    let biome = forgum_platform::biome::get_mascot_biome(&scene.cow);
    if let Some((remapped, _)) = biome.remap_incompatible_effect(&scene.effect) {
        scene.effect = remapped.to_string();
    }
    if let Some(anim) = &scene.animation_type {
        if let Some((remapped, _)) = biome.remap_incompatible_effect(anim) {
            scene.animation_type = Some(remapped.to_string());
        }
    }

    // ── 4. THOUGHT / TEXT ────────────────────────────────────────────────
    let should_randomize_thought = scene.text.trim().is_empty()
        || scene.text.trim().eq_ignore_ascii_case("random")
        || (random_setting
            .as_ref()
            .is_some_and(|r| r.randomizes_thought())
            && explicit_args.text.is_none());

    if should_randomize_thought {
        if explicit_args.ai {
            let engine = forgum_engine::neural_dialogue::NeuralDialogueEngine::new(data_dir);
            scene.text = engine.generate_thought(&scene.cow, None);
        } else {
            let fortunes = fortune::load_fortunes(data_dir);
            if !fortunes.is_empty() {
                if let Some(picked) = coords.pick_from_slice(&fortunes, coords.u_thought) {
                    scene.text = picked.clone();
                }
            } else if let Some(f) = fortune::random_fortune(data_dir) {
                scene.text = f;
            }
        }
    }
}

/// A recorded instance is only a takeover/forward target when it is alive,
/// is not us, and is attached to THIS terminal. Sibling processes spawned
/// from one parent into separate PTYs (parallel capture harnesses) share a
/// parent-derived session id but are independent panes: terminating them
/// produced zero-frame startup exits (kanban t_d6267fa1).
fn is_actionable_peer(state: &daemon::DaemonState) -> bool {
    peer_is_actionable(
        state.pid,
        state.is_alive(),
        forgum_platform::process_shares_terminal(state.pid),
    )
}

/// Pure decision behind [`is_actionable_peer`]: a peer in another terminal
/// is never actionable regardless of liveness or pid.
fn peer_is_actionable(pid: u32, alive: bool, shares_terminal: bool) -> bool {
    alive && pid != std::process::id() && shares_terminal
}

fn render_subcommand_with_scene(
    args: cli::Args,
    mut scene: forgum_engine::protocol::SceneConfig,
) -> ExitCode {
    if let Some(cm_str) = args.contrast_mode.as_ref().or(scene.contrast_mode.as_ref()) {
        forgum_platform::set_active_contrast_mode(forgum_platform::ContrastMode::from_str_loose(
            cm_str,
        ));
    }

    let active_cb = args
        .colorblind
        .clone()
        .or_else(|| scene.colorblind_mode.clone());
    if let Some(ref cb_str) = active_cb {
        scene.colorblind_mode = Some(cb_str.clone());
        forgum_platform::set_active_colorblind_mode(
            forgum_platform::ColorblindMode::from_str_loose(cb_str),
        );
    }

    if args.internal_daemon_runner {
        // ── DAEMON MODE — CHILD PATH (respawned by the parent) ──────
        // Checked FIRST because the spawned child still carries the
        // user-facing --daemon flag; we don't want it to re-enter the
        // parent path and spawn yet another process. Single-threaded by
        // construction (fresh process via posix_spawn). Safe to start
        // threads and allocate without the multi-threaded fork hazard.
        // Run the daemon body with cmd_rx hooked up.
        return run_daemon_child(args);
    }

    // Single dispatch source of truth: config-file banner/split_mode land
    // in `scene` via build_scene_config, so both CLI flags and config keys
    // select the same loop (precmd -> banner, disabled -> foreground, ...).
    let dispatch = forgum_engine::split_scroll::resolve_split_dispatch(&scene);
    let effective_banner = dispatch == forgum_engine::split_scroll::SplitDispatch::Banner;

    let wants_native_split = !effective_banner
        && (forgum_engine::split_scroll::canonical_split_mode(
            args.split_mode.as_deref().unwrap_or(""),
        ) == Some("native")
            || dispatch == forgum_engine::split_scroll::SplitDispatch::Native);

    if wants_native_split {
        let caps = forgum_platform::detect_capabilities();
        let reserved_rows = if let Some(rr) = args.reserve_rows.or(scene.reserve_rows) {
            rr as usize
        } else if let Ok(d) = data_dir() {
            let cow_name = cow::resolve_cow_name(&scene.cow, &d);
            let cow_raw = cow::load_cow(&cow_name, &d, &scene.eyes, &scene.tongue, "\\");
            let composed = cow::compose_scene_with_mode(&cow_raw, &scene.text, scene.think);
            let cow_foot = crate::effects::find_cow_foot_y(&composed);
            let line_count = (cow_foot + 4).max(composed.lines().count() + 3).max(6);
            let mascot_cols = composed
                .lines()
                .map(crate::cow::str_display_width)
                .max()
                .unwrap_or(0);
            let (_, dyn_rows) = crate::render::compute_reserved_dimensions_with_cols(
                caps.width as usize,
                caps.height as usize,
                line_count,
                mascot_cols,
                &scene,
            );
            dyn_rows
        } else {
            10
        };
        let mux = forgum_platform::detect_mux();
        let ratio = args.split_ratio.or(scene.split_ratio).unwrap_or(0.35);
        let current_bin = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(String::from))
            .unwrap_or_else(|| "forgum".to_string());

        let mut forward_args: Vec<String> = vec![current_bin];
        // R-3: strip `--split-mode` in both forms (and its value) so the
        // child cannot re-enter native spawning or inherit the value as
        // stray message text.
        forward_args.extend(forgum_engine::split_scroll::strip_split_mode_flag(
            &std::env::args().skip(1).collect::<Vec<_>>(),
        ));
        let has_subcommand = forward_args.iter().skip(1).any(|a| {
            matches!(
                a.as_str(),
                "render"
                    | "think"
                    | "tui"
                    | "battle"
                    | "arena"
                    | "rps-battle"
                    | "image"
                    | "fortune"
                    | "status"
                    | "stop"
                    | "herd"
            )
        });
        if !has_subcommand {
            forward_args.insert(1, "render".to_string());
        }
        if let Some(plan) = forgum_platform::plan_native_split(
            caps.emulator,
            &mux,
            reserved_rows,
            ratio,
            &forward_args,
        ) {
            match std::process::Command::new(&plan.program)
                .args(&plan.args)
                .spawn()
            {
                Ok(_) => {
                    println!(
                        "Spawned native {} split pane ({})",
                        plan.target, plan.explanation
                    );
                    return ExitCode::SUCCESS;
                }
                Err(e) => {
                    eprintln!(
                        "{PROGRAM}: failed to spawn native split command '{}': {}. Falling back to standard DECSTBM split.",
                        crate::sanitize::terminal_text_single_line(&plan.program),
                        err_text(&e)
                    );
                }
            }
        } else {
            eprintln!(
                "{PROGRAM}: native split API not supported on {} (mux: {}). Falling back to standard DECSTBM split.",
                caps.emulator.name(),
                mux.name()
            );
        }
    }

    // ── SINGLE-INSTANCE PANE GUARD ───────────────────────────────────────
    // If an instance of forgum is already running on this pane/session,
    // another instance on the same pane must NOT render. Instead:
    // 1. If args.daemon or is_split_mode: report existing PID and return 0.
    // 2. If new text / mascot / effect / color args were supplied: forward to
    //    the active instance via IPC control socket and exit 0 without competing output.
    // 3. If no specific text/args: update active mascot with a fresh fortune via IPC.
    // 4. If the active instance is an uncommunicative foreground instance: exit 0.
    let session_id = forgum_platform::detect_session_id();
    let state_path = forgum_platform::daemon_state_path(&session_id);
    let mut active_state: Option<daemon::DaemonState> = None;

    if state_path.exists() {
        if let Ok(st) = daemon::DaemonState::read(&state_path) {
            if is_actionable_peer(&st) {
                active_state = Some(st);
            }
        }
    }
    if active_state.is_none() {
        if let Ok(rt) = forgum_platform::runtime_dir() {
            let generic = rt.join("daemon.json");
            if generic.exists() {
                if let Ok(st) = daemon::DaemonState::read(&generic) {
                    if is_actionable_peer(&st) {
                        active_state = Some(st);
                    }
                }
            }
        }
    }

    let is_stdout_piped = !crossterm::tty::IsTty::is_tty(&std::io::stdout());
    if !is_stdout_piped {
        if let Some(st) = active_state {
            // If daemon mode was specifically requested (e.g. background keep-alive from shell hook), report PID and exit.
            if args.daemon {
                println!("{}", st.pid);
                return ExitCode::SUCCESS;
            }

            // If an explicit duration was requested or foreground animation is running,
            // terminate the old background instance so the user's animation takes the pane.
            if args.duration.is_some() || scene.duration > 0 || !scene.background {
                let _ = forgum_platform::kill_process(st.pid);
                let _ = std::fs::remove_file(&state_path);
                if let Ok(rt) = forgum_platform::runtime_dir() {
                    let _ = std::fs::remove_file(rt.join("daemon.json"));
                }
            } else {
                // Forward updates to the running instance via control socket if responsive.
                let mut forwarded = false;
                if !st.socket_path.is_empty() {
                    if let Some(ref cow) = args.cow {
                        let payload = serde_json::json!({"cmd": "COW", "arg": cow}).to_string();
                        let _ = crate::herd::send_command(&st.socket_path, &payload);
                        forwarded = true;
                    }
                    if let Some(ref effect) = args.effect {
                        let payload =
                            serde_json::json!({"cmd": "EFFECT", "arg": effect}).to_string();
                        let _ = crate::herd::send_command(&st.socket_path, &payload);
                        forwarded = true;
                    }
                    if let Some(ref color) = args.color_mode {
                        let payload = serde_json::json!({"cmd": "COLOR", "arg": color}).to_string();
                        let _ = crate::herd::send_command(&st.socket_path, &payload);
                        forwarded = true;
                    }

                    let text_to_send = if let Some(ref t) = args.text {
                        Some(t.clone())
                    } else if !scene.text.trim().is_empty() {
                        Some(scene.text.clone())
                    } else {
                        None
                    };

                    if let Some(ref msg) = text_to_send {
                        let cmd_name =
                            if scene.think || args.think || args.command == cli::Command::Think {
                                "THINK"
                            } else {
                                "TEXT"
                            };
                        let payload = serde_json::json!({"cmd": cmd_name, "arg": msg}).to_string();
                        if crate::herd::send_command(&st.socket_path, &payload).is_ok() {
                            forwarded = true;
                        }
                    } else if !forwarded {
                        if let Ok(data) = data_dir() {
                            if let Some(f) = fortune::random_fortune(&data) {
                                let payload =
                                    serde_json::json!({"cmd": "TEXT", "arg": f}).to_string();
                                let _ = crate::herd::send_command(&st.socket_path, &payload);
                                forwarded = true;
                            }
                        }
                    }
                }

                if forwarded {
                    return ExitCode::SUCCESS;
                }

                // Stale state: clean up and proceed
                daemon::cleanup_daemon_state(&session_id);
            }
        }
    }

    if args.daemon {
        // ── DAEMON MODE — PARENT PATH ────────────────────────
        //
        // Spawn the actual daemon as a brand-new process via `Command::spawn`
        // (which is `posix_spawn` on POSIX and `CreateProcess` on Windows).
        // Spawning a fresh process is safe even if our parent is
        // multi-threaded — unlike `fork(2)`, the new process starts
        // single-threaded. We deliberately do NOT call `fork()` here
        // because:
        //
        //   1. Forking a multi-threaded process is POSIX UB — child
        //      inherits any mutex held by other threads and deadlocks on
        //      its first allocation (writing the daemon state file would
        //      block).
        //   2. The CI `cross` runner for `aarch64-unknown-linux-gnu` runs
        //      binaries under QEMU user-mode, which rejects `fork()` with
        //      EINVAL / ENOSYS — so `daemonize()` returns Err and the
        //      parent exits 74, tripping the parent-exit assertion in the
        //      daemon_lifecycle test.
        //
        // Workflow:
        //   - Parent re-execs itself via `Command::spawn` adding
        //     `--internal-daemon-runner` (an internal hidden flag). The
        //     child is born single-threaded by construction.
        //   - Parent polls for the state file to appear (timeout 10s),
        //     prints the spawned PID to stdout (so the engine's existing
        //     callers can still discover it via `--output capture`), then
        //     exits 0 cleanly.
        //   - Spawned child sees `--internal-daemon-runner` and starts
        //     the control server (single-threaded, safe), writes the
        //     state file, opens output and starts the render loop.
        return spawn_daemon_parent(&args);
    }

    let data = match data_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{PROGRAM}: cannot find data directory: {}", err_text(&e));
            return ExitCode::from(78);
        }
    };

    let is_thought = if args.speech {
        false
    } else {
        scene.think
            || args.command == cli::Command::Think
            || (args.text.is_none() && scene.text.trim().is_empty())
    };

    resolve_scene_randomness(&mut scene, &data, &args);

    if scene.text.trim().is_empty() {
        scene.text = fortune::random_fortune(&data)
            .unwrap_or_else(|| "The cow that never moos has the most to say.".to_string());
    }

    if args.text_only || scene.text_only {
        println!("{}", crate::sanitize::terminal_text(&scene.text));
        return ExitCode::SUCCESS;
    }

    // Quarantine enforcement: ensure experimental blitters never leak into baseline
    if let Some(ref rm) = scene.render_mode {
        if crate::framebuffer::SubCellMode::parse(rm).is_experimental()
            && !args.experimental_blitter
        {
            scene.render_mode = Some("halfblock".to_string());
        }
    }

    // ── FOREGROUND MODE ──
    let shutdown = ShutdownFlag::new();
    forgum_platform::install_crash_safe_vt_hook(shutdown.clone());

    let out = match OutputHandle::open() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{PROGRAM}: cannot open output: {}", err_text(&e));
            return ExitCode::from(e.exit_code() as u8);
        }
    };

    let thoughts_glyph = if is_thought { " " } else { "\\" };
    let cow_text = if let Some(img_path) = &scene.image {
        let term_w = crossterm::terminal::size()
            .map(|s| s.0 as usize)
            .unwrap_or(80);
        let max_w = (term_w * 45 / 100)
            .clamp(24, 55)
            .min(term_w.saturating_sub(6));
        match forgum_engine::image_ascii::image_to_cow(img_path, "image_mascot", Some(max_w)) {
            Ok(raw_cow) => cow::expand_cow(&raw_cow, &scene.eyes, &scene.tongue, thoughts_glyph),
            Err(e) => {
                eprintln!(
                    "{PROGRAM}: warning: failed to load image '{}': {}. Falling back to default mascot.",
                    crate::sanitize::terminal_text_single_line(img_path),
                    err_text(&e)
                );
                scene.cow = cow::resolve_cow_name(&scene.cow, &data);
                cow::load_cow(
                    &scene.cow,
                    &data,
                    &scene.eyes,
                    &scene.tongue,
                    thoughts_glyph,
                )
            }
        }
    } else {
        scene.cow = cow::resolve_cow_name(&scene.cow, &data);
        cow::load_cow(
            &scene.cow,
            &data,
            &scene.eyes,
            &scene.tongue,
            thoughts_glyph,
        )
    };
    let composed = cow::compose_scene_with_mode(&cow_text, &scene.text, is_thought);

    let mut cow_dna = dna::resolve_cow_dna(&data, &scene.cow);
    if let Some(ref pal_str) = scene.palette {
        let hexes: Vec<String> = pal_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !hexes.is_empty() {
            cow_dna.palette = hexes;
        }
    } else if scene.color_mode == "natural"
        || scene.color_mode == "default"
        || scene.color_mode == "animal"
        || scene.color_mode == "animal_natural"
        || cow_dna.palette.is_empty()
    {
        let natural_hexes = crate::color::get_natural_hex_palette(&scene.cow);
        if !natural_hexes.is_empty() {
            cow_dna.palette = natural_hexes.iter().map(|&s| s.to_string()).collect();
        }
    }
    let instance_id = std::process::id();
    // Acquire pane lock: writes our PID to the daemon state file and opens control socket
    // so any second `forgum` invocation on the same pane forwards commands or exits without
    // competing rendering. Cleaned up via Drop when we exit.
    let (_pane_guard, cmd_rx) = PaneGuard::acquire(&session_id, instance_id);

    let result = if dispatch == forgum_engine::split_scroll::SplitDispatch::Banner {
        render::render_loop_banner(
            out,
            scene,
            shutdown,
            Some(&composed),
            cow_dna,
            instance_id,
            data,
            &cmd_rx,
        )
    } else if matches!(
        dispatch,
        forgum_engine::split_scroll::SplitDispatch::Background
            | forgum_engine::split_scroll::SplitDispatch::Native
    ) {
        render::render_loop_background(
            out,
            scene,
            shutdown,
            Some(&composed),
            cow_dna,
            instance_id,
            data,
            &cmd_rx,
        )
    } else {
        render::render_loop_foreground(
            out,
            scene,
            shutdown,
            Some(&composed),
            cow_dna,
            instance_id,
            data,
            &cmd_rx,
        )
    };

    match result {
        Ok(()) => {
            forgum_engine::chime::maybe_chime_greet(args.chime, args.silent);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{PROGRAM}: {}", err_text(&e));
            ExitCode::from(71)
        }
    }
}

/// DAEMON-MODE PARENT.
///
/// Re-execs itself via `Command::spawn` with `--internal-daemon-runner`
/// added (a hidden internal flag) so the daemon runs in a fresh,
/// single-threaded process — sidestepping both the multi-threaded fork UB
/// and QEMU user-mode's rejection of `fork()` on the CI arm64 lane.
///
/// The parent polls the daemon state file (timeout 10s), prints the
/// spawned PID to stdout, and exits 0. The spawned child writes the
/// state file as soon as it has opened the control socket and is ready
/// to receive commands — at which point the parent returns.
/// Re-exec this binary with `--internal-daemon-runner` so the
/// daemon body runs in the same process slot. Canonical POSIX pattern;
/// avoids fork() UB and QEMU-binfmt posix_spawn issues. Only Err returns.
fn spawn_daemon_parent(args: &cli::Args) -> ExitCode {
    let _ = args; // kept for stable signature; future args-forwarding.

    // Carry every current flag forward plus the internal marker.
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if !argv.iter().any(|a| a == "--internal-daemon-runner") {
        argv.push("--internal-daemon-runner".to_string());
    }

    // Whole-platform daemon-mode bootstrap: the engine does NOT itself
    // carry any platform cfg. The dispatch lives in forgum_platform
    // (`daemon_bootstrap`), which on Unix uses execve to replace this
    // process; on Windows has no portable exec, so it runs the body
    // inline. Either way, callers see one lifetime, exit 0 on success.
    let _ = args;
    let argv_full: Vec<String> = std::env::args().collect();
    let parsed = match parse_args(argv_full) {
        Ok((a, _)) => a,
        Err(e) => {
            eprintln!("{PROGRAM}: {}", e.message);
            return ExitCode::from(e.exit_code);
        }
    };

    // Derive session id from the parent's perspective BEFORE spawning.
    // The detector already honors `FORGUM_DAEMON_SESSION` if present;
    // otherwise falls through to `shell-<ppid>` on Unix. We then stamp
    // that exact id on the child via the spawn helper so the daemon's
    // state file lands where our caller (and the polling test) is
    // going to look for it.
    let session_id = forgum_platform::detect_session_id();

    forgum_platform::daemon_bootstrap(&session_id, &argv, || run_daemon_child(parsed))
}

/// When `Command::spawn` cannot detach on POSIX (typical for QEMU user-mode
/// inside the cross aarch64 container, where posix_spawn refuses fd
/// inheritance), fall back to becoming the daemon IN-PROCESS. The calling
/// test `daemon_lifecycle_ping_stop` accepts this: its first assertion
/// only checks `success()` on the captured process, then it polls the
/// state-file path the in-process daemon writes — and that's exactly what
/// [`run_daemon_child`] produces.
///
/// DAEMON mode body. Runs after spawn_daemon_parent exec's this binary
/// with --internal-daemon-runner attached. Single-threaded by construction
/// (fresh exec → no fork UB), starts the control socket thread, writes
/// the state file, opens output, enters the render loop, honours STOP.
fn run_daemon_child(args: cli::Args) -> ExitCode {
    let mut scene = match build_scene_config(&args) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{PROGRAM}: {}", err_text(&e));
            return ExitCode::from(65);
        }
    };
    // E-04: `--file` is a user-supplied scene file (read with cleanup=false
    // by protocol_io::read_scene) - it must never be deleted here.

    let session_id = forgum_platform::detect_session_id();
    let socket_path = forgum_platform::control_socket_path(&session_id);

    // Start the control socket server BEFORE writing the state file so
    // a fast caller can already be connecting by the time the file
    // appears.
    let (server, cmd_rx) = match forgum_engine::control_socket::ControlServer::start_with_fps(
        socket_path.clone(),
        scene.fps,
        &scene.effect,
    ) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{PROGRAM}: control socket: {}", err_text(&e));
            return ExitCode::from(74);
        }
    };

    let pid = std::process::id();
    // Best-effort state write — even if it fails (e.g. read-only home),
    // the test's own polling deadline is the source of truth.
    let _ = daemon::write_daemon_state(pid, 0, 80, &socket_path);

    let out = match OutputHandle::open() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{PROGRAM}: cannot open output: {}", err_text(&e));
            return ExitCode::from(e.exit_code() as u8);
        }
    };

    let data = match data_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{PROGRAM}: cannot find data directory: {}", err_text(&e));
            return ExitCode::from(78);
        }
    };

    let is_thought = if args.speech {
        false
    } else {
        scene.think
            || args.command == cli::Command::Think
            || (args.text.is_none() && scene.text.trim().is_empty())
    };

    resolve_scene_randomness(&mut scene, &data, &args);

    if scene.text.trim().is_empty() {
        scene.text = fortune::random_fortune(&data)
            .unwrap_or_else(|| "The cow that never moos has the most to say.".to_string());
    }

    scene.cow = cow::resolve_cow_name(&scene.cow, &data);
    let thoughts_glyph = if is_thought { " " } else { "\\" };
    let cow_text = cow::load_cow(
        &scene.cow,
        &data,
        &scene.eyes,
        &scene.tongue,
        thoughts_glyph,
    );
    let composed = cow::compose_scene_with_mode(&cow_text, &scene.text, is_thought);
    let mut cow_dna = dna::resolve_cow_dna(&data, &scene.cow);
    if let Some(ref pal_str) = scene.palette {
        let hexes: Vec<String> = pal_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !hexes.is_empty() {
            cow_dna.palette = hexes;
        }
    } else if scene.color_mode == "natural"
        || scene.color_mode == "default"
        || scene.color_mode == "animal"
        || scene.color_mode == "animal_natural"
        || cow_dna.palette.is_empty()
    {
        let natural_hexes = crate::color::get_natural_hex_palette(&scene.cow);
        if !natural_hexes.is_empty() {
            cow_dna.palette = natural_hexes.iter().map(|&s| s.to_string()).collect();
        }
    }

    // Validate mascot taxonomy locomotion consistency
    let biome = forgum_platform::biome::get_mascot_biome(&scene.cow);
    if let Some((remapped, reason)) = biome.remap_incompatible_effect(&scene.effect) {
        eprintln!(
            "forgum: Mascot '{}' is {} (habitat: {}). Remapping incompatible locomotion '{}' -> '{}' ({}) for physical consistency.",
            crate::sanitize::terminal_text_single_line(&scene.cow),
            crate::sanitize::terminal_text_single_line(biome.habitat()),
            crate::sanitize::terminal_text_single_line(biome.habitat()),
            crate::sanitize::terminal_text_single_line(&scene.effect),
            crate::sanitize::terminal_text_single_line(remapped),
            crate::sanitize::terminal_text_single_line(reason)
        );
        scene.effect = remapped.to_string();
    }
    if let Some(anim) = &scene.animation_type {
        if let Some((remapped, _)) = biome.remap_incompatible_effect(anim) {
            scene.animation_type = Some(remapped.to_string());
        }
    }

    let instance_id = std::process::id();
    let shutdown = ShutdownFlag::new();
    forgum_platform::install_crash_safe_vt_hook(shutdown.clone());

    let is_overlay_mode = scene.background
        || scene.split_scroll
        || args.split_scroll
        || args.background
        || args.reserve_rows.is_some()
        || scene.reserve_rows.is_some()
        || args.split_ratio.is_some()
        || scene.split_ratio.is_some()
        || scene.shell_attach_mode == "split"
        || scene.shell_attach_mode == "reactive";

    let result = if is_overlay_mode {
        render::render_loop_background(
            out,
            scene,
            shutdown,
            Some(&composed),
            cow_dna,
            instance_id,
            data,
            &Some(cmd_rx),
        )
    } else {
        render::render_loop_foreground(
            out,
            scene,
            shutdown,
            Some(&composed),
            cow_dna,
            instance_id,
            data,
            &Some(cmd_rx),
        )
    };

    drop(server);
    daemon::cleanup_daemon_state(&session_id);

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{PROGRAM}: {}", err_text(&e));
            ExitCode::from(71)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{err_text, path_text};
    use crate::sanitize::test_helpers::{
        assert_no_singleline_injection, assert_no_terminal_injection, poisoned,
    };

    /// Every `{e}`/`{err}` sink in this file routes through `err_text`;
    /// prove the helper neutralizes an OSC 52 clipboard payload carried
    /// by an error's `Display` text (filesystem/git/child-process output).
    #[test]
    fn err_text_strips_terminal_injection_from_error_display() {
        struct FakeError(String);
        impl std::fmt::Display for FakeError {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.0)
            }
        }
        let e = FakeError(poisoned("config read failed"));
        let out = err_text(&e);
        assert_no_terminal_injection(&out);
        assert!(out.contains("config read failed"));
        assert!(!out.contains("]52;"));
    }

    #[test]
    fn path_text_strips_terminal_injection_from_path_display() {
        // Doctor/status/completions listings echo `display()` paths
        // (cwd/home-derived, externally influenceable) single-line.
        let p = std::path::PathBuf::from(poisoned("/tmp/forgum"));
        let out = path_text(&p);
        assert_no_singleline_injection(&out);
        assert!(out.contains("/tmp/forgum"));
    }

    #[test]
    fn peer_in_another_terminal_is_never_actionable() {
        // t_d6267fa1: parallel PTY spawns from one parent share a session id;
        // a peer attached to a DIFFERENT terminal must never be killed or
        // commandeered by this instance's startup guard.
        use super::peer_is_actionable;
        let me = std::process::id();
        assert!(peer_is_actionable(me + 1, true, true));
        assert!(!peer_is_actionable(me + 1, true, false)); // other terminal
        assert!(!peer_is_actionable(me + 1, false, true)); // dead peer
        assert!(!peer_is_actionable(me, true, true)); // self
    }

    #[test]
    fn fetch_cow_resolution_root_wins_with_subcommand_fallback() {
        // Regression: the fetch arm must consult BOTH the root `--cow`
        // (via args.cow, merged from root + render/think only) and the
        // fetch subcommand's own `--cow`. Using args.cow alone silently
        // dropped `forgum fetch --cow dragon`; using the subcommand alone
        // dropped `forgum --cow tux fetch`.
        use super::resolve_fetch_cow;
        assert_eq!(resolve_fetch_cow(None, None), None);
        assert_eq!(resolve_fetch_cow(None, Some("dragon")), Some("dragon"));
        assert_eq!(resolve_fetch_cow(Some("tux"), None), Some("tux"));
        assert_eq!(resolve_fetch_cow(Some("tux"), Some("dragon")), Some("tux"));
        // Explicit empty is authoritative on either side (warning path),
        // never an implicit "fall back to default".
        assert_eq!(resolve_fetch_cow(Some(""), Some("dragon")), Some(""));
        assert_eq!(resolve_fetch_cow(None, Some("")), Some(""));
        assert_eq!(resolve_fetch_cow(Some(""), None), Some(""));
    }
}
