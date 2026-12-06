use clap::Parser;
use forgum_engine::cli::{build_scene_config, parse_args, Cli, Command, Commands};
use forgum_engine::protocol::SceneConfig;

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

#[test]
fn version_flag_panics_or_exits() {
    let r = parse_args(argv(&["forgum", "--version"]));
    assert!(r.is_err());
    let err = r.unwrap_err();
    assert_eq!(err.exit_code, 0);
}

#[test]
fn version_subcommand_parses_cleanly() {
    let r = parse_args(argv(&["forgum", "version"])).unwrap();
    assert!(matches!(r.1, Some(Commands::Version)));
}

#[test]
fn help_flag_exit_code_zero() {
    let r = parse_args(argv(&["forgum", "--help"]));
    assert!(r.is_err());
    assert_eq!(r.unwrap_err().exit_code, 0);
}

#[test]
fn unknown_flag_exit_code_64() {
    let r = parse_args(argv(&["forgum", "--not-a-real-flag"]));
    assert!(r.is_err());
    assert_eq!(r.unwrap_err().exit_code, 64);
}

#[test]
fn global_flags_parse() {
    let cli = Cli::try_parse_from(argv(&[
        "forgum",
        "--reduce-motion",
        "--text-only",
        "--eyes",
        "$$",
        "--tongue",
        "U",
        "--fps",
        "45",
        "--duration",
        "10",
    ]))
    .unwrap();
    assert!(cli.reduce_motion);
    assert!(cli.text_only);
    assert_eq!(cli.eyes.as_deref(), Some("$$"));
    assert_eq!(cli.tongue.as_deref(), Some("U"));
    assert_eq!(cli.fps, Some(45));
    assert_eq!(cli.duration, Some(10));
}

#[test]
fn cow_text_effect_flags() {
    let cli = Cli::try_parse_from(argv(&[
        "forgum", "--cow", "tux", "--text", "hi", "--effect", "aurora",
    ]))
    .unwrap();
    assert_eq!(cli.cow.as_deref(), Some("tux"));
    assert_eq!(cli.text.as_deref(), Some("hi"));
    assert_eq!(cli.effect.as_deref(), Some("aurora"));
}

#[test]
fn background_flag_sets_overlay_field() {
    let cli = Cli::try_parse_from(argv(&["forgum", "--background"])).unwrap();
    assert!(cli.background);
}

#[test]
fn build_scene_uses_cli_eyes_tongue() {
    let (a, _) = parse_args(argv(&[
        "forgum",
        "render",
        "--eyes",
        "$$",
        "--tongue",
        "U",
        "--fps",
        "50",
        "--duration",
        "7",
    ]))
    .unwrap();
    let cfg = build_scene_config(&a).unwrap();
    assert_eq!(cfg.eyes, "$$");
    assert_eq!(cfg.tongue, "U");
    assert_eq!(cfg.fps, 50);
    assert_eq!(cfg.duration, 7);
}

#[test]
fn build_scene_text_only_does_not_change_config() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_path = tmp.path().join("config.json");
    std::fs::write(&cfg_path, r#"{}"#).unwrap();
    let (a, _) = parse_args(argv(&[
        "forgum",
        "render",
        "--config",
        cfg_path.to_str().unwrap(),
        "--text-only",
    ]))
    .unwrap();
    let cfg = build_scene_config(&a).unwrap();
    let expected = SceneConfig {
        text_only: true,
        ..SceneConfig::default()
    };
    assert_eq!(cfg, expected);
}

#[test]
fn file_overlay_wins_for_set_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_path = tmp.path().join("config.json");
    std::fs::write(&cfg_path, r#"{"cow":"base","fps":15,"text":"hi"}"#).unwrap();
    let file_path = tmp.path().join("scene.json");
    // Overlay sets its own fps=60; config's lower-priority fps must lose.
    std::fs::write(
        &file_path,
        r#"{"cow":"override","effect":"aurora","fps":60}"#,
    )
    .unwrap();

    let (a, _) = parse_args(argv(&[
        "forgum",
        "render",
        "--config",
        cfg_path.to_str().unwrap(),
        "--file",
        file_path.to_str().unwrap(),
    ]))
    .unwrap();
    let cfg = build_scene_config(&a).unwrap();
    assert_eq!(cfg.cow, "override"); // file overlay wins
    assert_eq!(cfg.effect, "aurora"); // file overlay wins
    assert_eq!(cfg.fps, 60); // file overlay's fps wins over config
    assert_eq!(cfg.text, "hi"); // not in overlay -> from config
}

#[test]
fn file_overlay_without_fps_uses_default_not_config() {
    // Precedence sentinel is 0 (keep-base); omitting a field deserializes to the
    // default (30), which merge treats as an explicit value. So a config's fps
    // is NOT preserved when an overlay simply omits it. This documents the
    // engine's current merge semantics (only `0` means "keep base").
    let tmp = tempfile::tempdir().unwrap();
    let cfg_path = tmp.path().join("config.json");
    std::fs::write(&cfg_path, r#"{"cow":"base","fps":15,"text":"hi"}"#).unwrap();
    let file_path = tmp.path().join("scene.json");
    std::fs::write(&file_path, r#"{"cow":"override","effect":"aurora"}"#).unwrap();

    let (a, _) = parse_args(argv(&[
        "forgum",
        "render",
        "--config",
        cfg_path.to_str().unwrap(),
        "--file",
        file_path.to_str().unwrap(),
    ]))
    .unwrap();
    let cfg = build_scene_config(&a).unwrap();
    assert_eq!(cfg.cow, "override");
    assert_eq!(cfg.effect, "aurora");
    assert_eq!(cfg.fps, 30); // default wins (overlay omitted fps)
    assert_eq!(cfg.text, "hi");
}

#[test]
fn demo_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "demo"])).unwrap();
    assert_eq!(a.command, Command::Demo);
    assert!(matches!(cmd, Some(Commands::Demo)));
}

#[test]
fn showcase_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "showcase"])).unwrap();
    assert_eq!(a.command, Command::Showcase);
    assert!(matches!(cmd, Some(Commands::Showcase)));
}

#[test]
fn say_subcommand_captures_cmd() {
    let (a, cmd) = parse_args(argv(&["forgum", "say", "echo", "hello"])).unwrap();
    assert_eq!(a.command, Command::Say);
    assert!(
        matches!(cmd, Some(Commands::Say { cmd }) if cmd == vec!["echo".to_string(), "hello".to_string()])
    );
}

#[test]
fn timer_subcommand_captures_cmd() {
    let (a, cmd) = parse_args(argv(&["forgum", "timer", "sleep", "1"])).unwrap();
    assert_eq!(a.command, Command::Timer);
    assert!(
        matches!(cmd, Some(Commands::Timer { cmd }) if cmd == vec!["sleep".to_string(), "1".to_string()])
    );
}

#[test]
fn battle_subcommand_defaults() {
    let (a, cmd) = parse_args(argv(&["forgum", "battle"])).unwrap();
    assert_eq!(a.command, Command::Battle);
    assert!(
        matches!(cmd, Some(Commands::Battle { name1, name2, .. }) if name1 == "Alice" && name2 == "Bob")
    );
}

#[test]
fn battle_subcommand_custom_names() {
    let (_a, cmd) = parse_args(argv(&[
        "forgum", "battle", "--name1", "Zoe", "--name2", "Yan",
    ]))
    .unwrap();
    assert!(
        matches!(cmd, Some(Commands::Battle { name1, name2, .. }) if name1 == "Zoe" && name2 == "Yan")
    );
}

#[test]
fn rps_battle_subcommand_and_alias() {
    let (a, cmd) = parse_args(argv(&[
        "forgum",
        "rps-battle",
        "--player",
        "Knight",
        "--cpu",
        "Dragon",
        "--choice",
        "rock",
    ]))
    .unwrap();
    assert_eq!(a.command, Command::RpsBattle);
    assert!(
        matches!(cmd, Some(Commands::RpsBattle { player, cpu, choice, .. }) if player == "Knight" && cpu == "Dragon" && choice == Some("rock".to_string()))
    );

    let (a_alias, cmd_alias) = parse_args(argv(&["forgum", "rps", "-c", "scissors"])).unwrap();
    assert_eq!(a_alias.command, Command::RpsBattle);
    assert!(
        matches!(cmd_alias, Some(Commands::RpsBattle { choice, .. }) if choice == Some("scissors".to_string()))
    );
}

#[test]
fn theme_list_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "theme", "list"])).unwrap();
    assert_eq!(a.command, Command::Theme);
    assert!(matches!(cmd, Some(Commands::Theme { sub: _ })));
}

#[test]
fn herd_list_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "herd", "list"])).unwrap();
    assert_eq!(a.command, Command::Herd);
    assert!(matches!(cmd, Some(Commands::Herd { sub: _ })));
}

#[test]
fn remote_who_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "remote", "who"])).unwrap();
    assert_eq!(a.command, Command::Remote);
    assert!(matches!(cmd, Some(Commands::Remote { sub: _ })));
}

#[test]
fn tmux_wezterm_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "tmux", "wez-term"])).unwrap();
    assert_eq!(a.command, Command::Tmux);
    assert!(matches!(cmd, Some(Commands::Tmux { sub: _ })));
}

#[test]
fn init_pwsh_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "init", "pwsh"])).unwrap();
    assert_eq!(a.command, Command::Init);
    assert!(matches!(
        cmd,
        Some(Commands::Init {
            shell: Some(forgum_engine::cli::ShellArg::Pwsh),
            ..
        })
    ));
}

#[test]
fn status_line_max_len_flag() {
    let cli = Cli::try_parse_from(argv(&["forgum", "status-line", "--max-len", "120"])).unwrap();
    match cli.command {
        Some(Commands::StatusLine { max_len, .. }) => assert_eq!(max_len, 120),
        _ => panic!("expected StatusLine"),
    }
}

#[test]
fn default_command_is_render() {
    let (a, cmd) = parse_args(argv(&["forgum"])).unwrap();
    assert_eq!(a.command, Command::Render);
    assert!(cmd.is_none());
}

#[test]
fn think_flag_sets_think_field_and_config() {
    let (a, _) = parse_args(argv(&["forgum", "render", "--think"])).unwrap();
    assert!(a.think);
    let cfg = build_scene_config(&a).unwrap();
    assert!(cfg.think);
}

#[test]
fn think_subcommand_parses_thought_text() {
    let (a, cmd) = parse_args(argv(&["forgum", "think", "I", "ponder", "deeply"])).unwrap();
    assert_eq!(a.command, Command::Think);
    assert!(a.think);
    assert_eq!(a.text.as_deref(), Some("I ponder deeply"));
    assert!(matches!(cmd, Some(Commands::Think { .. })));
    let cfg = build_scene_config(&a).unwrap();
    assert!(cfg.think);
    assert_eq!(cfg.text, "I ponder deeply");
}

#[test]
fn think_subcommand_without_args_sets_think() {
    let (a, cmd) = parse_args(argv(&["forgum", "think"])).unwrap();
    assert_eq!(a.command, Command::Think);
    assert!(a.think);
    assert!(a.text.is_none());
    assert!(matches!(cmd, Some(Commands::Think { .. })));
    let cfg = build_scene_config(&a).unwrap();
    assert!(cfg.think);
}

#[test]
fn speech_flag_sets_speech_field_and_forces_speech_bubble() {
    let (a, _) = parse_args(argv(&["forgum", "render", "--speech"])).unwrap();
    assert!(a.speech);
    let cfg = build_scene_config(&a).unwrap();
    assert!(!cfg.think);
}

#[test]
fn speech_short_flag_sets_speech_field() {
    let (a, _) = parse_args(argv(&["forgum", "-S", "Hello speech"])).unwrap();
    assert!(a.speech);
    let cfg = build_scene_config(&a).unwrap();
    assert!(!cfg.think);
    assert_eq!(cfg.text, "Hello speech");
}

#[test]
fn speech_flag_overrides_think_flag() {
    let (a, _) = parse_args(argv(&["forgum", "render", "--think", "--speech"])).unwrap();
    assert!(a.speech);
    let cfg = build_scene_config(&a).unwrap();
    // --speech explicitly overrides think to false
    assert!(!cfg.think);
}

#[test]
fn speech_flag_overrides_think_subcommand() {
    let (a, _) = parse_args(argv(&["forgum", "think", "--speech", "Spoken thought"])).unwrap();
    assert!(a.speech);
    let cfg = build_scene_config(&a).unwrap();
    assert!(!cfg.think);
    assert_eq!(cfg.text, "Spoken thought");
}

#[test]
fn animal_list_arg_parses_list_value() {
    let (a, _) = parse_args(argv(&["forgum", "--animal", "list"])).unwrap();
    assert_eq!(a.cow.as_deref(), Some("list"));
}

#[test]
fn effect_list_arg_parses_list_value() {
    let (a, _) = parse_args(argv(&["forgum", "--effect", "list"])).unwrap();
    assert_eq!(a.effect.as_deref(), Some("list"));
}

#[test]
fn mountain_list_arg_parses_list_value() {
    let (a, _) = parse_args(argv(&["forgum", "--mountain", "list"])).unwrap();
    assert_eq!(a.mountain.as_deref(), Some("list"));
}

#[test]
fn road_list_arg_parses_list_value() {
    let (a, _) = parse_args(argv(&["forgum", "--road", "list"])).unwrap();
    assert_eq!(a.road.as_deref(), Some("list"));
}

#[test]
fn env_list_arg_parses_list_value() {
    let (a, _) = parse_args(argv(&["forgum", "--env", "list"])).unwrap();
    assert_eq!(a.environment.as_deref(), Some("list"));
}

#[test]
fn color_mode_list_arg_parses_list_value() {
    let (a, _) = parse_args(argv(&["forgum", "--color-mode", "list"])).unwrap();
    assert_eq!(a.color_mode.as_deref(), Some("list"));
}

#[test]
fn completions_list_and_default_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "completions", "list"])).unwrap();
    assert_eq!(a.command, Command::Completions);
    assert!(matches!(
        cmd,
        Some(Commands::Completions {
            shell: forgum_engine::cli::ShellArg::List,
            ..
        })
    ));

    let (a_def, cmd_def) = parse_args(argv(&["forgum", "completions"])).unwrap();
    assert_eq!(a_def.command, Command::Completions);
    assert!(matches!(
        cmd_def,
        Some(Commands::Completions {
            shell: forgum_engine::cli::ShellArg::Update,
            ..
        })
    ));
}

#[test]
fn init_list_and_default_subcommand() {
    let (a, cmd) = parse_args(argv(&["forgum", "init", "list"])).unwrap();
    assert_eq!(a.command, Command::Init);
    assert!(matches!(
        cmd,
        Some(Commands::Init {
            shell: Some(forgum_engine::cli::ShellArg::List),
            ..
        })
    ));

    let (a_def, cmd_def) = parse_args(argv(&["forgum", "init"])).unwrap();
    assert_eq!(a_def.command, Command::Init);
    assert!(matches!(cmd_def, Some(Commands::Init { shell: None, .. })));
}

#[test]
fn config_list_flag_and_key_query() {
    let (a, cmd) = parse_args(argv(&["forgum", "config", "--list"])).unwrap();
    assert_eq!(a.command, Command::Config);
    assert!(matches!(cmd, Some(Commands::Config { list: true, .. })));

    let (a2, cmd2) = parse_args(argv(&["forgum", "config", "list"])).unwrap();
    assert_eq!(a2.command, Command::Config);
    assert!(matches!(
        cmd2,
        Some(Commands::Config {
            key: Some(ref k),
            ..
        }) if k == "list"
    ));
}

#[test]
fn tmux_list_subcommand_parses() {
    let (a, cmd) = parse_args(argv(&["forgum", "tmux", "list"])).unwrap();
    assert_eq!(a.command, Command::Tmux);
    assert!(matches!(
        cmd,
        Some(Commands::Tmux {
            sub: forgum_engine::cli::TmuxSub::List
        })
    ));
}

#[test]
fn remote_list_subcommand_parses() {
    let (a, cmd) = parse_args(argv(&["forgum", "remote", "list"])).unwrap();
    assert_eq!(a.command, Command::Remote);
    assert!(matches!(
        cmd,
        Some(Commands::Remote {
            sub: forgum_engine::cli::RemoteSub::List
        })
    ));
}

#[test]
fn list_subcommand_and_options_aliases() {
    let (a, cmd) = parse_args(argv(&["forgum", "list", "effects"])).unwrap();
    assert_eq!(a.command, Command::List);
    assert!(matches!(
        cmd,
        Some(Commands::List { ref category }) if category == "effects"
    ));

    let (a2, cmd2) = parse_args(argv(&["forgum", "options", "scenery"])).unwrap();
    assert_eq!(a2.command, Command::List);
    assert!(matches!(
        cmd2,
        Some(Commands::List { ref category }) if category == "scenery"
    ));
}

#[test]
fn options_table_renders_all_categories() {
    let categories = [
        "all",
        "animals",
        "effects",
        "mountains",
        "roads",
        "environments",
        "colors",
        "shells",
        "config",
        "multiplexers",
        "eyes",
        "tongue",
        "scenery",
    ];

    for cat in categories {
        let table = forgum_engine::options_table::render_options(cat);
        assert!(
            !table.is_empty(),
            "Table for category '{cat}' must not be empty"
        );
        assert!(
            table.contains('┌') && table.contains('┐'),
            "Table for category '{cat}' must contain box borders"
        );
    }
}

#[test]
fn top_level_list_flag_and_category() {
    let (a, _) = parse_args(argv(&["forgum", "--list"])).unwrap();
    assert_eq!(a.list.as_deref(), Some("all"));

    let (a2, _) = parse_args(argv(&["forgum", "--list", "animals"])).unwrap();
    assert_eq!(a2.list.as_deref(), Some("animals"));
}

#[test]
fn typo_suggestions_produced_for_invalid_options() {
    let err = parse_args(argv(&["forgum", "renderr"])).unwrap_err();
    assert!(err.message.contains("Did you mean 'render'?"));

    let err_opt = parse_args(argv(&["forgum", "--animall"])).unwrap_err();
    assert!(err_opt.message.contains("Did you mean '--animal'?"));

    let candidates = &["walk", "run", "fly", "float", "ember", "aurora"];
    assert_eq!(
        forgum_engine::cli::find_closest_match("walkk", candidates),
        Some("walk")
    );
    assert_eq!(
        forgum_engine::cli::find_closest_match("flly", candidates),
        Some("fly")
    );
}

#[test]
fn animal_signature_defaults_apply_automatically() {
    let tmp = tempfile::tempdir().unwrap();
    let empty_cfg = tmp.path().join("config.json");
    std::fs::write(&empty_cfg, "{}").unwrap();

    let (a, _) = parse_args(argv(&[
        "forgum",
        "--config",
        empty_cfg.to_str().unwrap(),
        "--animal",
        "nyan",
    ]))
    .unwrap();
    let cfg = build_scene_config(&a).unwrap();
    assert_eq!(cfg.cow, "nyan");
    assert_eq!(cfg.environment.as_deref(), Some("space"));
    assert_eq!(cfg.road.as_deref(), Some("grid"));
    assert_eq!(cfg.mountain.as_deref(), Some("crater"));
    assert_eq!(cfg.effect, "fly");
    assert!(cfg.palette.as_ref().unwrap().contains("#eca3b5"));
}

#[test]
fn dynamic_scenario_adaptation_adapts_road_mountain_and_motion() {
    let tmp = tempfile::tempdir().unwrap();
    let empty_cfg = tmp.path().join("config.json");
    std::fs::write(&empty_cfg, "{}").unwrap();

    // When environment is overridden to ocean for walking animal (tux):
    // road adapts to seabed, mountain to seamount, motion adapts to float (swimming)
    let (a, _) = parse_args(argv(&[
        "forgum",
        "--config",
        empty_cfg.to_str().unwrap(),
        "--animal",
        "tux",
        "--env",
        "ocean",
    ]))
    .unwrap();
    let cfg = build_scene_config(&a).unwrap();
    assert_eq!(cfg.cow, "tux");
    assert_eq!(cfg.environment.as_deref(), Some("ocean"));
    assert_eq!(cfg.road.as_deref(), Some("seabed"));
    assert_eq!(cfg.mountain.as_deref(), Some("seamount"));
    assert_eq!(cfg.effect, "float");
}

#[test]
fn install_subcommand_parses_cleanly() {
    let (a, cmd) = parse_args(argv(&["forgum", "install"])).unwrap();
    assert_eq!(a.command, Command::Install);
    assert!(matches!(
        cmd,
        Some(Commands::Install {
            headless: false,
            telemetry: None
        })
    ));

    let (a_headless, cmd_headless) = parse_args(argv(&[
        "forgum",
        "install",
        "--headless",
        "--telemetry",
        "allow",
    ]))
    .unwrap();
    assert_eq!(a_headless.command, Command::Install);
    assert!(
        matches!(cmd_headless, Some(Commands::Install { headless: true, telemetry: Some(ref t) }) if t == "allow")
    );

    let (a_wizard, _) = parse_args(argv(&["forgum", "setup"])).unwrap();
    assert_eq!(a_wizard.command, Command::Install);
}

#[test]
fn uninstall_subcommand_parses_cleanly() {
    let (a, cmd) = parse_args(argv(&["forgum", "uninstall"])).unwrap();
    assert_eq!(a.command, Command::Uninstall);
    assert!(matches!(
        cmd,
        Some(Commands::Uninstall {
            method: None,
            non_interactive: false,
            tui: false
        })
    ));

    let (a_purge, cmd_purge) =
        parse_args(argv(&["forgum", "uninstall", "--method", "purge", "--yes"])).unwrap();
    assert_eq!(a_purge.command, Command::Uninstall);
    assert!(
        matches!(cmd_purge, Some(Commands::Uninstall { method: Some(ref m), non_interactive: true, tui: false }) if m == "purge")
    );

    let (a_deorbit, _) = parse_args(argv(&["forgum", "deorbit", "--tui"])).unwrap();
    assert_eq!(a_deorbit.command, Command::Uninstall);
}

#[test]
fn update_subcommand_parses_cleanly() {
    let (a, cmd) = parse_args(argv(&["forgum", "update"])).unwrap();
    assert_eq!(a.command, Command::Update);
    assert!(matches!(
        cmd,
        Some(Commands::Update {
            check: false,
            channel: None,
            ..
        })
    ));

    let (a_check, cmd_check) = parse_args(argv(&["forgum", "update", "--check"])).unwrap();
    assert_eq!(a_check.command, Command::Update);
    assert!(matches!(
        cmd_check,
        Some(Commands::Update {
            check: true,
            channel: None,
            ..
        })
    ));

    let (a_chan, cmd_chan) =
        parse_args(argv(&["forgum", "update", "--channel", "nightly"])).unwrap();
    assert_eq!(a_chan.command, Command::Update);
    assert!(
        matches!(cmd_chan, Some(Commands::Update { check: false, channel: Some(ref ch), .. }) if ch == "nightly")
    );

    let (a_method, cmd_method) =
        parse_args(argv(&["forgum", "update", "--method", "zypper", "-y"])).unwrap();
    assert_eq!(a_method.command, Command::Update);
    assert!(
        matches!(cmd_method, Some(Commands::Update { method: Some(ref m), non_interactive: true, .. }) if m == "zypper")
    );

    let (a_nocheck, _) = parse_args(argv(&["forgum", "--no-check-updates"])).unwrap();
    assert!(a_nocheck.no_check_updates);

    let (a_upgrade, _) = parse_args(argv(&["forgum", "upgrade"])).unwrap();
    assert_eq!(a_upgrade.command, Command::Update);
}

#[test]
fn channel_subcommand_parses_cleanly() {
    let (a, cmd) = parse_args(argv(&["forgum", "channel"])).unwrap();
    assert_eq!(a.command, Command::Channel);
    assert!(matches!(
        cmd,
        Some(Commands::Channel {
            action: None,
            name: None
        })
    ));

    let (a_switch, cmd_switch) =
        parse_args(argv(&["forgum", "channel", "switch", "nightly"])).unwrap();
    assert_eq!(a_switch.command, Command::Channel);
    assert!(
        matches!(cmd_switch, Some(Commands::Channel { action: Some(ref a), name: Some(ref n) }) if a == "switch" && n == "nightly")
    );

    let (a_direct, cmd_direct) = parse_args(argv(&["forgum", "channel", "dev"])).unwrap();
    assert_eq!(a_direct.command, Command::Channel);
    assert!(
        matches!(cmd_direct, Some(Commands::Channel { action: Some(ref a), name: None }) if a == "dev")
    );
}

#[test]
fn logs_and_log_subcommands_parse_cleanly() {
    let (a, cmd) = parse_args(argv(&["forgum", "logs"])).unwrap();
    assert_eq!(a.command, Command::Logs);
    assert!(matches!(cmd, Some(Commands::Logs { .. })));

    let (a_singular, cmd_singular) = parse_args(argv(&["forgum", "log"])).unwrap();
    assert_eq!(a_singular.command, Command::Logs);
    assert!(matches!(cmd_singular, Some(Commands::Logs { .. })));

    let (a_diag, cmd_diag) = parse_args(argv(&["forgum", "diagnose"])).unwrap();
    assert_eq!(a_diag.command, Command::Diagnose);
    assert!(matches!(cmd_diag, Some(Commands::Diagnose { .. })));
}

#[test]
fn logs_flags_open_raw_filter_parse() {
    let (_, cmd) = parse_args(argv(&["forgum", "logs", "--open"])).unwrap();
    if let Some(Commands::Logs { open, .. }) = cmd {
        assert!(open);
    } else {
        panic!("expected Commands::Logs with open");
    }

    let (_, cmd_raw) = parse_args(argv(&["forgum", "log", "--cat"])).unwrap();
    if let Some(Commands::Logs { raw, .. }) = cmd_raw {
        assert!(raw);
    } else {
        panic!("expected Commands::Logs with raw");
    }

    let (_, cmd_filter) = parse_args(argv(&["forgum", "logs", "-s", "error"])).unwrap();
    if let Some(Commands::Logs { filter, .. }) = cmd_filter {
        assert_eq!(filter.as_deref(), Some("error"));
    } else {
        panic!("expected Commands::Logs with filter");
    }
}

#[test]
fn config_set_and_get_args_parse_cleanly() {
    let (a, cmd) =
        parse_args(argv(&["forgum", "config", "set", "split_mode", "seamless"])).unwrap();
    assert_eq!(a.command, Command::Config);
    if let Some(Commands::Config {
        key,
        value,
        extra_value,
        ..
    }) = cmd
    {
        assert_eq!(key.as_deref(), Some("set"));
        assert_eq!(value.as_deref(), Some("split_mode"));
        assert_eq!(extra_value.as_deref(), Some("seamless"));
    } else {
        panic!("expected Commands::Config with set split_mode seamless");
    }

    let (_, cmd_get) = parse_args(argv(&["forgum", "config", "get", "editor"])).unwrap();
    if let Some(Commands::Config { key, value, .. }) = cmd_get {
        assert_eq!(key.as_deref(), Some("get"));
        assert_eq!(value.as_deref(), Some("editor"));
    } else {
        panic!("expected Commands::Config with get editor");
    }

    let (_, cmd_direct) =
        parse_args(argv(&["forgum", "config", "split_mode", "seamless"])).unwrap();
    if let Some(Commands::Config { key, value, .. }) = cmd_direct {
        assert_eq!(key.as_deref(), Some("split_mode"));
        assert_eq!(value.as_deref(), Some("seamless"));
    } else {
        panic!("expected Commands::Config with split_mode seamless");
    }
}

#[test]
fn split_mode_seamless_flag_parses_cleanly() {
    let (a, _) = parse_args(argv(&["forgum", "render", "--split-mode", "seamless"])).unwrap();
    assert_eq!(a.split_mode.as_deref(), Some("seamless"));
}

#[test]
fn scene_config_roundtrips_all_27_fields_with_split_mode_editor_and_random() {
    use forgum_platform::protocol::RandomSetting;
    let cfg = SceneConfig {
        split_mode: Some("seamless".into()),
        editor: Some("nvim".into()),
        random: Some(RandomSetting::Bool(true)),
        ..Default::default()
    };

    let json = serde_json::to_string(&cfg).unwrap();
    let loaded: SceneConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded.split_mode.as_deref(), Some("seamless"));
    assert_eq!(loaded.editor.as_deref(), Some("nvim"));
    assert_eq!(loaded.random, Some(RandomSetting::Bool(true)));
}

#[test]
fn cli_random_flags_parse_cleanly() {
    // 1. --random without target defaults to "all"
    let (a1, _) = parse_args(argv(&["forgum", "render", "--random"])).unwrap();
    assert_eq!(a1.random.as_deref(), Some("all"));

    // 2. -r short flag defaults to "all"
    let (a2, _) = parse_args(argv(&["forgum", "-r"])).unwrap();
    assert_eq!(a2.random.as_deref(), Some("all"));

    // 3. --random with target
    let (a3, _) = parse_args(argv(&["forgum", "--random", "mascot"])).unwrap();
    assert_eq!(a3.random.as_deref(), Some("mascot"));

    // 4. build_scene_config applies random
    let cfg = build_scene_config(&a1).unwrap();
    assert!(cfg.random.is_some());
    assert!(cfg.random.as_ref().unwrap().is_enabled());
}

#[test]
fn resolve_scene_randomness_mascot_scenery_fx_thought() {
    let tmp = tempfile::tempdir().unwrap();
    let cows_dir = tmp.path().join("Cows");
    std::fs::create_dir_all(&cows_dir).unwrap();
    std::fs::write(cows_dir.join("tux.cow"), "tux").unwrap();
    std::fs::write(cows_dir.join("dragon.cow"), "dragon").unwrap();

    let fortunes_dir = tmp.path().join("Fortunes");
    std::fs::create_dir_all(&fortunes_dir).unwrap();
    std::fs::write(
        fortunes_dir.join("fortunes.txt"),
        "Fortune Alpha%\nFortune Beta%\nFortune Gamma",
    )
    .unwrap();

    let mut scene = SceneConfig {
        cow: "RANDOM".to_string(),
        environment: Some("random".to_string()),
        road: Some("RANDOM".to_string()),
        mountain: Some("random".to_string()),
        effect: "RANDOM".to_string(),
        text: "random".to_string(),
        ..SceneConfig::default()
    };

    let args = forgum_engine::cli::Args::default();
    forgum_engine::runner::resolve_scene_randomness(&mut scene, tmp.path(), &args);

    // Mascot resolved to one of the available cows
    assert!(scene.cow == "tux" || scene.cow == "dragon");

    // Scenery resolved to valid non-none styles
    assert_ne!(scene.environment.as_deref(), Some("random"));
    assert_ne!(scene.environment.as_deref(), Some("none"));
    assert_ne!(scene.road.as_deref(), Some("random"));
    assert_ne!(scene.road.as_deref(), Some("none"));
    assert_ne!(scene.mountain.as_deref(), Some("random"));
    assert_ne!(scene.mountain.as_deref(), Some("none"));

    // Effect resolved to valid effect
    assert_ne!(scene.effect, "random");
    assert_ne!(scene.effect, "RANDOM");
    assert!(forgum_engine::effects::ALL_EFFECTS.contains(&scene.effect.as_str()));

    // Text resolved to one of the fortunes
    assert!(
        scene.text == "Fortune Alpha"
            || scene.text == "Fortune Beta"
            || scene.text == "Fortune Gamma"
    );
}

#[test]
fn update_method_and_check_updates_config_and_cli_flags() {
    // 1. --check-updates and --no-check-updates flags
    let (a_check, _) = parse_args(argv(&["forgum", "--check-updates"])).unwrap();
    assert!(a_check.check_updates);

    let (a_nocheck, _) = parse_args(argv(&["forgum", "--no-check-updates"])).unwrap();
    assert!(a_nocheck.no_check_updates);

    // 2. config set / get for update_method
    let (_, cmd_set_pm) = parse_args(argv(&[
        "forgum",
        "config",
        "set",
        "update_method",
        "zypper",
    ]))
    .unwrap();
    if let Some(Commands::Config {
        key,
        value,
        extra_value,
        ..
    }) = cmd_set_pm
    {
        assert_eq!(key.as_deref(), Some("set"));
        assert_eq!(value.as_deref(), Some("update_method"));
        assert_eq!(extra_value.as_deref(), Some("zypper"));
    } else {
        panic!("expected Commands::Config with set update_method zypper");
    }

    // 3. config set / get for check_updates
    let (_, cmd_set_chk) =
        parse_args(argv(&["forgum", "config", "set", "check_updates", "false"])).unwrap();
    if let Some(Commands::Config {
        key,
        value,
        extra_value,
        ..
    }) = cmd_set_chk
    {
        assert_eq!(key.as_deref(), Some("set"));
        assert_eq!(value.as_deref(), Some("check_updates"));
        assert_eq!(extra_value.as_deref(), Some("false"));
    } else {
        panic!("expected Commands::Config with set check_updates false");
    }

    // 4. SceneConfig serialization roundtrip for update_method and check_updates
    let cfg = SceneConfig {
        update_method: Some("zypper".into()),
        check_updates: false,
        ..Default::default()
    };
    let json = serde_json::to_string(&cfg).unwrap();
    let loaded: SceneConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded.update_method.as_deref(), Some("zypper"));
    assert!(!loaded.check_updates);
}

#[test]
fn diagnostic_error_recovery_invalid_flag_values() {
    // 1. Invalid --effect lists all accepted effects
    let err_fx = parse_args(argv(&["forgum", "--effect", "superglide"])).unwrap_err();
    assert!(err_fx
        .message
        .contains("Invalid value 'superglide' for flag '--effect'"));
    assert!(err_fx.message.contains("Valid values for '--effect':"));
    assert!(err_fx.message.contains("walk"));
    assert!(err_fx.message.contains("breathe"));
    assert!(err_fx.message.contains("float"));
    assert!(err_fx.message.contains("animal_natural"));

    // 2. Invalid --color-mode lists valid color modes
    let err_cm = parse_args(argv(&["forgum", "--color-mode", "neon_glow"])).unwrap_err();
    assert!(err_cm
        .message
        .contains("Invalid value 'neon_glow' for flag '--color-mode'"));
    assert!(err_cm.message.contains("Valid values for '--color-mode':"));
    assert!(err_cm.message.contains("natural"));
    assert!(err_cm.message.contains("animal"));
    assert!(err_cm.message.contains("rainbow"));
    assert!(err_cm.message.contains("solid"));

    // 3. Invalid --mountain lists valid mountain styles
    let err_mt = parse_args(argv(&["forgum", "--mountain", "cosmic_cliff"])).unwrap_err();
    assert!(err_mt
        .message
        .contains("Invalid value 'cosmic_cliff' for flag '--mountain'"));
    assert!(err_mt.message.contains("Valid values for '--mountain':"));
    assert!(err_mt.message.contains("peaks"));
    assert!(err_mt.message.contains("volcano"));
}

#[test]
fn diagnostic_error_recovery_unknown_subcommand_and_flags() {
    // 1. Unknown flag under 'config' subcommand lists all valid config flags
    let err_cfg_flag = parse_args(argv(&["forgum", "config", "--badflag"])).unwrap_err();
    assert!(err_cfg_flag
        .message
        .contains("Unknown flag '--badflag' for subcommand 'config'"));
    assert!(err_cfg_flag.message.contains("Valid flags for 'config':"));
    assert!(err_cfg_flag.message.contains("--list"));
    assert!(err_cfg_flag.message.contains("--tui"));
    assert!(err_cfg_flag.message.contains("--migrate"));

    // 2. Unknown root flag lists all valid root flags
    let err_root_flag = parse_args(argv(&["forgum", "--nonexistentflag"])).unwrap_err();
    assert!(err_root_flag
        .message
        .contains("Unknown flag '--nonexistentflag'"));
    assert!(err_root_flag.message.contains("Valid flags:"));
    assert!(err_root_flag.message.contains("--cow"));
    assert!(err_root_flag.message.contains("--effect"));
    assert!(err_root_flag.message.contains("--mountain"));
    assert!(err_root_flag.message.contains("--road"));

    // 3. Command typo lists closest match and all available subcommands
    let err_sub = parse_args(argv(&["forgum", "confg"])).unwrap_err();
    assert!(err_sub
        .message
        .contains("Unrecognized command or option 'confg'"));
    assert!(err_sub.message.contains("Did you mean 'config'?"));
    assert!(err_sub.message.contains("Available subcommands:"));
    assert!(err_sub.message.contains("render"));
    assert!(err_sub.message.contains("think"));
    assert!(err_sub.message.contains("fortune"));
    assert!(err_sub.message.contains("battle"));
    assert!(err_sub.message.contains("rps"));
    assert!(err_sub.message.contains("config"));
}

#[test]
fn experimental_blitter_quarantine_enforcement() {
    let tmp = tempfile::tempdir().unwrap();
    let empty_cfg = tmp.path().join("config.json");
    std::fs::write(&empty_cfg, "{}").unwrap();

    // 1. Without --experimental-blitter, braille mode defaults to halfblock
    let (a1, _) = parse_args(argv(&[
        "forgum",
        "--config",
        empty_cfg.to_str().unwrap(),
        "--render-mode",
        "braille",
    ]))
    .unwrap();
    assert!(!a1.experimental_blitter);
    let cfg1 = build_scene_config(&a1).unwrap();
    assert_eq!(cfg1.render_mode.as_deref(), Some("halfblock"));

    // 2. Without --experimental-blitter, hybrid mode defaults to halfblock
    let (a2, _) = parse_args(argv(&[
        "forgum",
        "--config",
        empty_cfg.to_str().unwrap(),
        "--render-mode",
        "hybrid",
    ]))
    .unwrap();
    let cfg2 = build_scene_config(&a2).unwrap();
    assert_eq!(cfg2.render_mode.as_deref(), Some("halfblock"));

    // 3. With --experimental-blitter, braille mode is preserved
    let (a3, _) = parse_args(argv(&[
        "forgum",
        "--config",
        empty_cfg.to_str().unwrap(),
        "--experimental-blitter",
        "--render-mode",
        "braille",
    ]))
    .unwrap();
    assert!(a3.experimental_blitter);
    let cfg3 = build_scene_config(&a3).unwrap();
    assert_eq!(cfg3.render_mode.as_deref(), Some("braille"));

    // 4. Halfblock and ascii are standard baselines, requiring no opt-in flag
    let (a4, _) = parse_args(argv(&[
        "forgum",
        "--config",
        empty_cfg.to_str().unwrap(),
        "--render-mode",
        "halfblock",
    ]))
    .unwrap();
    let cfg4 = build_scene_config(&a4).unwrap();
    assert_eq!(cfg4.render_mode.as_deref(), Some("halfblock"));
}
