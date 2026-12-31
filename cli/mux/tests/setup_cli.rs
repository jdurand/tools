use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

fn mux_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mux-session-manager"))
}

#[test]
fn setup_rex_writes_helper_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");
    let rex_init = xdg.join("rex/init.lua");
    fs::create_dir_all(rex_init.parent().unwrap()).unwrap();
    fs::write(&rex_init, "-- existing config\n").unwrap();

    for _ in 0..2 {
        let output = Command::new(mux_bin())
            .args([
                "setup",
                "rex",
                "--keybind",
                "ctrl+a>s",
                "--no-reload",
                "--bin",
                "/usr/local/bin/mux-session-manager",
            ])
            .env_clear()
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("run mux setup rex");
        assert!(
            output.status.success(),
            "setup rex failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let helper = xdg.join("tmux-session-manager/rex.lua");
    let helper_text = fs::read_to_string(&helper).unwrap();
    assert!(helper_text.contains("mux_session_manager"));
    assert!(helper_text.contains("MUX_REX_HANDOFF = \"osc-title\""));
    assert!(helper_text.contains("/usr/local/bin/mux-session-manager"));

    let init_text = fs::read_to_string(&rex_init).unwrap();
    assert_eq!(
        init_text.matches("-- mux-session-manager").count(),
        1,
        "setup rex must be idempotent:\n{init_text}"
    );
    assert!(init_text.contains(".bind(\"ctrl+a>s\")"), "{init_text}");
}

#[test]
fn setup_rex_print_and_module_only_do_not_touch_init_lua() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");
    let rex_init = xdg.join("rex/init.lua");

    let printed = Command::new(mux_bin())
        .args(["setup", "rex", "--print"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .expect("run mux setup rex --print");
    assert!(printed.status.success());
    let stdout = String::from_utf8_lossy(&printed.stdout);
    assert!(stdout.contains("rex.action{"), "{stdout}");
    assert!(!xdg.join("tmux-session-manager/rex.lua").exists());
    assert!(!rex_init.exists());

    let module_only = Command::new(mux_bin())
        .args(["setup", "rex", "--module-only", "--no-reload"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .expect("run mux setup rex --module-only");
    assert!(module_only.status.success());
    assert!(xdg.join("tmux-session-manager/rex.lua").exists());
    assert!(!rex_init.exists());
}

#[test]
fn generated_rex_lua_passes_rex_1_0_1_behavior_test_when_lua_is_available() {
    let lua = ["lua", "lua5.4", "lua5.1"]
        .into_iter()
        .find(|bin| Command::new(bin).arg("-v").output().is_ok());
    let Some(lua) = lua else {
        return;
    };

    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("rex.lua");
    let printed = Command::new(mux_bin())
        .args([
            "setup",
            "rex",
            "--print",
            "--bin",
            "/usr/local/bin/mux-session-manager",
        ])
        .output()
        .unwrap();
    assert!(printed.status.success());
    fs::write(&helper, &printed.stdout).unwrap();

    let driver = dir.path().join("driver.lua");
    fs::write(
        &driver,
        format!(
            r#"
local actions, bindings, new_layers, closed_layers, execs, starts = {{}}, {{}}, {{}}, {{}}, {{}}, {{}}
local block_calls = 0
local existing_layer = nil

rex = {{
  action = function(spec) actions[spec.name] = spec end,
  bind = function(key, name) bindings[key] = name end,
  call = function(method)
    if method == "session.list" then
      return {{ sessions = {{ {{ session_id = "session:local-a", label = "dotfiles" }} }} }}
    end
    return {{}}
  end,
  layout = {{ block = function(spec) return spec end }},
  session = {{
    view = function()
      local layers = {{
        {{ kind = "tiled", blocks = {{ {{ block_id = "block:tiled", label = "shell" }} }} }},
      }}
      if existing_layer then
        layers[#layers + 1] = existing_layer
      end
      return {{
        active_window_id = "window:1",
        windows = {{ {{ window_id = "window:1", focused_block_id = "block:tiled", layers = layers }} }},
      }}
    end,
    new_layer = function(spec)
      new_layers[#new_layers + 1] = spec
      return {{ layer_id = "layer:picker-1", block_ids = {{ "block:picker-1" }} }}, nil
    end,
    close_layer = function(args)
      closed_layers[#closed_layers + 1] = args.layer_id
      return {{}}, nil
    end,
  }},
  block = {{
    call = function(_, method)
      block_calls = block_calls + 1
      if method == "process" then
        return {{ foreground = {{ cwd = "/tmp/work" }} }}
      end
      return {{}}
    end,
  }},
  log = function() end,
  exec = setmetatable({{
    start = function(argv, opts)
      assert(opts.detach == true and opts.env.REX_SERVER == false)
      starts[#starts + 1] = argv
      return {{}}, nil
    end,
  }}, {{
    __call = function(_, argv)
      execs[#execs + 1] = argv
      return {{ ok = true, stdout = '{{"host_id":"mac","sessions":[]}}\n' }}
    end,
  }}),
}}

local mux = dofile({helper:?}).bind("ctrl+a>s")
assert(bindings["ctrl+a>s"] == "mux_session_manager")
assert(actions.mux_session_manager)

-- Local open: asks block.process for cwd, no subprocesses, no watcher.
actions.mux_session_manager.run({{ block_id = "block:tiled", session_id = "session:local-a", client_id = "client:mac" }})
assert(block_calls == 1 and #new_layers == 1 and #execs == 0 and #starts == 0)
assert(new_layers[1].layout.options.cwd == "/tmp/work")
assert(new_layers[1].layout.options.env == nil)

-- Toggle closed when floating layer is already open.
existing_layer = {{ kind = "floating", layer_id = "layer:picker-1", blocks = {{ {{ label = mux.label }} }} }}
actions.mux_session_manager.run({{ block_id = "block:tiled", session_id = "session:local-a" }})
assert(#closed_layers == 1 and closed_layers[1] == "layer:picker-1")
existing_layer = nil

-- Remote open: skips block.process, snapshots via rex-handoff, spawns detached watcher.
block_calls = 0
actions.mux_session_manager.run({{
  server = "studio",
  block_id = "block:tiled",
  session_id = "session:remote-a",
  client_id = "client:mac",
}})
assert(block_calls == 0)
assert(#execs == 1 and table.concat(execs[1], " "):find("rex-handoff snapshot --remote-host studio --previous-session dotfiles", 1, true))
local env = new_layers[2].layout.options.env
assert(env and env.MUX_REX_HANDOFF == "osc-title" and env.MUX_REX_SNAPSHOT == '{{"host_id":"mac","sessions":[]}}')
assert(#starts == 1 and table.concat(starts[1], " "):find("rex-handoff watch --server studio --session session:remote-a --block block:picker-1 --layer layer:picker-1 --client client:mac", 1, true))
"#,
            helper = helper.display().to_string(),
        ),
    )
    .unwrap();

    let status = Command::new(lua).arg(&driver).status().unwrap();
    assert!(status.success(), "generated rex.lua failed under {lua}");
}

#[test]
fn setup_tmux_writes_helper_and_supports_floating_pane() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");
    let tmux_rc = home.join(".tmux.conf");

    let output = Command::new(mux_bin())
        .args([
            "setup",
            "tmux",
            "--floating-pane",
            "--keybind",
            "s",
            "--no-reload",
            "--bin",
            "/usr/local/bin/mux-session-manager",
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .expect("run mux setup tmux");
    assert!(
        output.status.success(),
        "setup tmux failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let helper = xdg.join("tmux-session-manager/tmux.conf");
    let helper_text = fs::read_to_string(&helper).unwrap();
    assert!(
        helper_text.contains(
            "set -gq @mux-toggle \"'/usr/local/bin/mux-session-manager' toggle --floating-pane\""
        ),
        "{helper_text}"
    );
    assert!(
        !helper_text.contains("\nbind-key "),
        "helper must not define keybindings directly:\n{helper_text}"
    );
    let rc_text = fs::read_to_string(&tmux_rc).unwrap();
    assert!(rc_text.contains("source-file -q"), "{rc_text}");
    assert!(
        rc_text.contains(
            "bind-key s run-shell -b \"#{@mux-toggle} --pane '#{pane_id}' --client '#{client_tty}'\""
        ),
        "{rc_text}"
    );

    // Second run is idempotent.
    let again = Command::new(mux_bin())
        .args(["setup", "tmux", "--no-reload"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(again.status.success());
    let rc_after = fs::read_to_string(&tmux_rc).unwrap();
    assert_eq!(rc_after.matches("# mux-session-manager").count(), 1);
    let helper_default = fs::read_to_string(&helper).unwrap();
    assert!(!helper_default.contains("--floating-pane"), "{helper_default}");
}

#[test]
fn toggle_handles_kill_popup_floating_pane_and_scratch_session() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("tmux.log");
    let fake_tmux = dir.path().join("tmux");
    fs::write(
        &fake_tmux,
        r#"#!/usr/bin/env python3
import os, sys
with open(os.environ["FAKE_TMUX_LOG"], "a", encoding="utf-8") as fh:
    fh.write(" ".join(sys.argv[1:]) + "\n")
if sys.argv[1:3] == ["display-message", "-p"]:
    print(os.environ["FAKE_TMUX_INFO"])
"#,
    )
    .unwrap();
    fs::set_permissions(&fake_tmux, fs::Permissions::from_mode(0o755)).unwrap();

    let run = |info: &str, extra: &[&str]| -> String {
        fs::write(&log, "").unwrap();
        let mut cmd = Command::new(mux_bin());
        cmd.arg("toggle")
            .args(extra)
            .args([
                "--tmux-bin",
                &fake_tmux.display().to_string(),
                "--bin",
                "/usr/local/bin/mux-session-manager",
            ])
            .env_clear()
            .env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path().join(".config"))
            .env("FAKE_TMUX_LOG", &log)
            .env("FAKE_TMUX_INFO", info);
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "toggle failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        fs::read_to_string(&log).unwrap()
    };

    // 1. Already inside mux pane -> kills pane.
    let kill_log = run("%9\tmux-session-manager --no-popup\twork\t/tmp/repo", &[]);
    assert!(kill_log.contains("kill-pane -t %9"), "{kill_log}");

    // 2. Normal pane (stock display-popup) with explicit pane & client targeting.
    let popup_log = run(
        "%2\tfish\twork\t/tmp/repo\t/dev/ttys004",
        &["--pane", "%2", "--client", "/dev/ttys004"],
    );
    assert!(
        popup_log.contains("display-message -p -t %2 "),
        "{popup_log}"
    );
    assert!(
        popup_log.contains("display-popup -E -c /dev/ttys004 -t %2 -w 60% -h 40% -d /tmp/repo '/usr/local/bin/mux-session-manager' --no-popup"),
        "{popup_log}"
    );

    // 3. Normal pane (--floating-pane) with explicit pane targeting.
    let float_log = run("%2\tfish\twork\t/tmp/repo", &["--floating-pane", "--pane", "%2"]);
    assert!(
        float_log.contains("new-pane -t %2 -c /tmp/repo -x 60% -y 40% -X 20% -Y 30% -S fg=#33ccff -R fg=#33ccff '/usr/local/bin/mux-session-manager' --no-popup"),
        "{float_log}"
    );

    // 4. Scratch session -> detaches targeted client and re-invokes `mux toggle` preserving mode.
    let scratch_log = run(
        "%5\tfish\tscratch-terminal\t/tmp/repo\t/dev/ttys009",
        &["--floating-pane", "--client", "/dev/ttys009"],
    );
    assert!(
        scratch_log.contains("detach-client -t /dev/ttys009"),
        "{scratch_log}"
    );
    assert!(
        scratch_log.contains("run-shell -b '/usr/local/bin/mux-session-manager' toggle --floating-pane"),
        "{scratch_log}"
    );

    // 5. Outer-quoted `pane_start_command` (tmux format) is still recognized as mux pane.
    let quoted_kill = run(
        "%11\t\"'/usr/local/bin/mux' --no-popup\"\twork\t/tmp/repo",
        &[],
    );
    assert!(quoted_kill.contains("kill-pane -t %11"), "{quoted_kill}");
}

#[test]
fn doctor_and_repair_fix_broken_rex_setup() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");
    let rex_init = xdg.join("rex/init.lua");
    fs::create_dir_all(rex_init.parent().unwrap()).unwrap();
    fs::write(&rex_init, "-- empty config\n").unwrap();

    // Write a stale/broken helper referencing rex.exec.session and a dead binary path.
    let helper = xdg.join("tmux-session-manager/rex.lua");
    fs::create_dir_all(helper.parent().unwrap()).unwrap();
    fs::write(
        &helper,
        "local configured = \"/nonexistent/mux\"\nrex.exec.session({\"mktemp\"})\n",
    )
    .unwrap();

    let reload_flag = dir.path().join("reloaded");
    let fake_rex = dir.path().join("rex");
    fs::write(
        &fake_rex,
        format!(
            r#"#!/usr/bin/env python3
import os, sys
flag = {flag:?}
args = sys.argv[1:]
if args == ["version"]:
    print("rex 1.0.1")
elif args == ["config", "check"]:
    print("ok")
elif args == ["config", "reload"]:
    open(flag, "w").write("reloaded")
elif args == ["actions", "--json"]:
    if os.path.exists(flag):
        print('{{"actions":[{{"name":"mux_session_manager"}}]}}')
    else:
        print('{{"actions":[]}}')
"#,
            flag = reload_flag.display().to_string()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_rex, fs::Permissions::from_mode(0o755)).unwrap();

    // 1. Doctor fails on broken helper + missing init.lua include.
    let doc_before = Command::new(mux_bin())
        .args(["doctor", "rex", "--rex-bin", &fake_rex.display().to_string()])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(!doc_before.status.success());
    let before_out = String::from_utf8_lossy(&doc_before.stdout);
    assert!(before_out.contains("outdated or corrupted"), "{before_out}");
    assert!(
        before_out.contains("missing or non-executable binary"),
        "{before_out}"
    );
    assert!(before_out.contains("does not include mux helper"), "{before_out}");

    // 2. Repair --dry-run does not modify files.
    let dry = Command::new(mux_bin())
        .args([
            "repair",
            "rex",
            "--dry-run",
            "--rex-bin",
            &fake_rex.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(dry.status.success());
    assert!(!reload_flag.exists());

    // 3. Real repair fixes helper, appends include, reloads Rex, and passes doctor.
    let repaired = Command::new(mux_bin())
        .args([
            "repair",
            "rex",
            "--bin",
            &mux_bin().display().to_string(),
            "--rex-bin",
            &fake_rex.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(
        repaired.status.success(),
        "repair rex failed:\n{}\n{}",
        String::from_utf8_lossy(&repaired.stdout),
        String::from_utf8_lossy(&repaired.stderr)
    );
    assert!(reload_flag.exists());
    let after_out = String::from_utf8_lossy(&repaired.stdout);
    assert!(after_out.contains("all checks passed"), "{after_out}");
}

#[test]
fn doctor_and_repair_fix_broken_tmux_setup_including_modular_includes() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");

    // Modular tmux config: ~/.tmux.conf sources keymaps.conf which sources mux's tmux.conf.
    let keymaps = home.join(".tmux.keymaps.conf");
    fs::write(
        &keymaps,
        "source-file -q \"~/.config/tmux-session-manager/tmux.conf\"\n",
    )
    .unwrap();
    fs::write(home.join(".tmux.conf"), "source-file $HOME/.tmux.keymaps.conf\n").unwrap();

    // Fake stock tmux (no `new-pane -X/-Y`).
    let fake_tmux = dir.path().join("tmux");
    fs::write(
        &fake_tmux,
        r#"#!/usr/bin/env python3
import sys
if sys.argv[1:] == ["-V"]:
    print("tmux 3.4")
elif sys.argv[1:3] == ["list-commands", "new-pane"]:
    sys.exit(1)
"#,
    )
    .unwrap();
    fs::set_permissions(&fake_tmux, fs::Permissions::from_mode(0o755)).unwrap();

    // Write a broken helper using --floating-pane and a dead binary path.
    let helper = xdg.join("tmux-session-manager/tmux.conf");
    fs::create_dir_all(helper.parent().unwrap()).unwrap();
    fs::write(
        &helper,
        "set -gq @mux-toggle \"'/dead/path/mux' toggle --floating-pane\"\n",
    )
    .unwrap();

    let doc_before = Command::new(mux_bin())
        .args([
            "doctor",
            "tmux",
            "--tmux-bin",
            &fake_tmux.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(!doc_before.status.success());
    let before_out = String::from_utf8_lossy(&doc_before.stdout);
    assert!(
        before_out.contains("missing or non-executable binary"),
        "{before_out}"
    );
    assert!(before_out.contains("lacks `new-pane -X/-Y`"), "{before_out}");
    // Modular 1-level source-file include must be recognized (no false error).
    assert!(
        before_out.contains("tmux config sources mux helper"),
        "{before_out}"
    );

    // Repair downgrades unsupported --floating-pane to display-popup and
    // refreshes the binary path without duplicating source-file in ~/.tmux.conf.
    let repaired = Command::new(mux_bin())
        .args([
            "repair",
            "tmux",
            "--no-reload",
            "--bin",
            &mux_bin().display().to_string(),
            "--tmux-bin",
            &fake_tmux.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(
        repaired.status.success(),
        "repair tmux failed:\n{}\n{}",
        String::from_utf8_lossy(&repaired.stdout),
        String::from_utf8_lossy(&repaired.stderr)
    );
    let helper_after = fs::read_to_string(&helper).unwrap();
    assert!(helper_after.contains("set -gq @mux-toggle "), "{helper_after}");
    assert!(!helper_after.contains("--floating-pane"), "{helper_after}");
    let rc_after = fs::read_to_string(home.join(".tmux.conf")).unwrap();
    assert!(!rc_after.contains("# mux-session-manager"), "{rc_after}");
}

#[test]
fn setup_updates_managed_keybind_in_place_and_quotes_special_tmux_keys() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");
    let rex_init = xdg.join("rex/init.lua");
    fs::create_dir_all(rex_init.parent().unwrap()).unwrap();
    fs::write(&rex_init, "-- top\n").unwrap();

    // First Rex setup with ctrl+a>s, then update to cmd+k, then none.
    for (key, expected_present, expected_absent) in [
        ("ctrl+a>s", ".bind(\"ctrl+a>s\")", ".bind(\"cmd+k\")"),
        ("cmd+k", ".bind(\"cmd+k\")", ".bind(\"ctrl+a>s\")"),
        ("none", "dofile(", ".bind("),
    ] {
        let out = Command::new(mux_bin())
            .args(["setup", "rex", "--keybind", key, "--no-reload"])
            .env_clear()
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", &xdg)
            .output()
            .unwrap();
        assert!(out.status.success());
        let text = fs::read_to_string(&rex_init).unwrap();
        assert!(text.contains("-- top"), "{text}");
        assert_eq!(text.matches("-- mux-session-manager").count(), 1, "{text}");
        assert!(text.contains(expected_present), "{text}");
        assert!(!text.contains(expected_absent), "{text}");
    }

    // Tmux setup with `;` quotes the key and updates/removes on `--keybind none`.
    let tmux_rc = home.join(".tmux.conf");
    fs::write(&tmux_rc, "# user tmux config\n").unwrap();
    let out = Command::new(mux_bin())
        .args(["setup", "tmux", "--keybind", ";", "--no-reload"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(out.status.success());
    let rc_semi = fs::read_to_string(&tmux_rc).unwrap();
    assert!(
        rc_semi.contains(
            "bind-key ';' run-shell -b \"#{@mux-toggle} --pane '#{pane_id}' --client '#{client_tty}'\""
        ),
        "{rc_semi}"
    );

    // Adding a second user-defined shortcut immediately after the managed block
    // must be preserved when rerunning `mux setup tmux`.
    let mut with_extra = rc_semi.clone();
    with_extra.push_str("bind-key S run-shell -b \"#{@mux-toggle}\"\n");
    fs::write(&tmux_rc, &with_extra).unwrap();

    let out_none = Command::new(mux_bin())
        .args(["setup", "tmux", "--keybind", "none", "--no-reload"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(out_none.status.success());
    let rc_none = fs::read_to_string(&tmux_rc).unwrap();
    assert!(rc_none.contains("# user tmux config"), "{rc_none}");
    assert!(rc_none.contains("source-file -q"), "{rc_none}");
    assert!(!rc_none.contains("bind-key ';'"), "{rc_none}");
    assert!(
        rc_none.contains("bind-key S run-shell -b \"#{@mux-toggle}\""),
        "adjacent user binding must not be deleted:\n{rc_none}"
    );
}

#[test]
fn doctor_and_repair_enforce_target_flags_and_skip_unconfigured_backends() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");

    // Target-specific flags require explicit `rex` or `tmux`.
    for args in [
        &["doctor", "--config", "/tmp/foo"][..],
        &["repair", "--config", "/tmp/foo"][..],
        &["repair", "--keybind", "s"][..],
        &["repair", "--keybind", "none"][..],
    ] {
        let out = Command::new(mux_bin())
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", &xdg)
            .output()
            .unwrap();
        assert!(!out.status.success(), "expected failure for {args:?}");
    }

    // With invalid config.json and no configured backends, both doctor and repair exit non-zero.
    let cfg = xdg.join("tmux-session-manager/config.json");
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    fs::write(&cfg, "{invalid json").unwrap();
    for cmd in ["doctor", "repair"] {
        let out = Command::new(mux_bin())
            .arg(cmd)
            .env_clear()
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", &xdg)
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "expected {cmd} to fail on invalid config.json:\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    // Valid config + unconfigured tmux RC -> auto repair must NOT modify ~/.tmux.conf.
    fs::remove_file(&cfg).unwrap();
    let tmux_rc = home.join(".tmux.conf");
    fs::write(&tmux_rc, "# untouched user tmux\n").unwrap();
    let out = Command::new(mux_bin())
        .args(["repair", "--no-reload"])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        fs::read_to_string(&tmux_rc).unwrap(),
        "# untouched user tmux\n"
    );
    assert!(!xdg.join("tmux-session-manager/tmux.conf").exists());
}

#[test]
fn doctor_detects_commented_includes_and_quoted_modular_paths_and_repair_refreshes_bin() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");

    // Quoted modular tmux path with spaces.
    let spaced_dir = home.join("config files");
    fs::create_dir_all(&spaced_dir).unwrap();
    fs::write(
        spaced_dir.join("keymaps.conf"),
        "source-file -q \"~/.config/tmux-session-manager/tmux.conf\"\n",
    )
    .unwrap();
    fs::write(
        home.join(".tmux.conf"),
        "source-file \"$HOME/config files/keymaps.conf\"\n",
    )
    .unwrap();

    let fake_tmux = dir.path().join("tmux");
    fs::write(&fake_tmux, "#!/bin/sh\necho 'tmux 3.4'\n").unwrap();
    fs::set_permissions(&fake_tmux, fs::Permissions::from_mode(0o755)).unwrap();

    let helper = xdg.join("tmux-session-manager/tmux.conf");
    fs::create_dir_all(helper.parent().unwrap()).unwrap();
    // Commented-out @mux-toggle must fail validation.
    fs::write(
        &helper,
        format!(
            "# set -gq @mux-toggle \"'{}' toggle\"\n",
            mux_bin().display()
        ),
    )
    .unwrap();

    let doc = Command::new(mux_bin())
        .args([
            "doctor",
            "tmux",
            "--tmux-bin",
            &fake_tmux.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(!doc.status.success());
    let doc_out = String::from_utf8_lossy(&doc.stdout);
    assert!(doc_out.contains("outdated or corrupted"), "{doc_out}");
    assert!(
        doc_out.contains("tmux config sources mux helper"),
        "quoted path with spaces was not resolved:\n{doc_out}"
    );

    // Repair fixes helper, then a second `repair --bin` updates even a healthy helper.
    let rep1 = Command::new(mux_bin())
        .args([
            "repair",
            "tmux",
            "--no-reload",
            "--bin",
            &mux_bin().display().to_string(),
            "--tmux-bin",
            &fake_tmux.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(rep1.status.success());

    let custom_bin = dir.path().join("custom-mux");
    fs::write(&custom_bin, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&custom_bin, fs::Permissions::from_mode(0o755)).unwrap();
    let rep2 = Command::new(mux_bin())
        .args([
            "repair",
            "tmux",
            "--no-reload",
            "--bin",
            &custom_bin.display().to_string(),
            "--tmux-bin",
            &fake_tmux.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(rep2.status.success());
    let helper_text = fs::read_to_string(&helper).unwrap();
    assert!(
        helper_text.contains(&custom_bin.display().to_string()),
        "expected --bin to update healthy helper:\n{helper_text}"
    );
}

#[test]
fn repair_tmux_does_not_steal_unrelated_user_key_and_doctor_rejects_non_executable_bin() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");

    let fake_tmux = dir.path().join("tmux");
    fs::write(&fake_tmux, "#!/bin/sh\necho 'tmux 3.4'\n").unwrap();
    fs::set_permissions(&fake_tmux, fs::Permissions::from_mode(0o755)).unwrap();

    // Unmarked tmux.conf with an unrelated `bind r` must keep default `s` on repair.
    let tmux_rc = home.join(".tmux.conf");
    fs::write(&tmux_rc, "bind r source-file ~/.tmux.conf\n").unwrap();

    let non_exec = dir.path().join("not-executable-mux");
    fs::write(&non_exec, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();

    let helper = xdg.join("tmux-session-manager/tmux.conf");
    fs::create_dir_all(helper.parent().unwrap()).unwrap();
    fs::write(
        &helper,
        format!("set -gq @mux-toggle \"'{}' toggle\"\n", non_exec.display()),
    )
    .unwrap();

    let doc = Command::new(mux_bin())
        .args([
            "doctor",
            "tmux",
            "--tmux-bin",
            &fake_tmux.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(!doc.status.success());
    let doc_out = String::from_utf8_lossy(&doc.stdout);
    assert!(
        doc_out.contains("missing or non-executable binary"),
        "expected mode-0644 binary to fail doctor:\n{doc_out}"
    );

    let rep = Command::new(mux_bin())
        .args([
            "repair",
            "tmux",
            "--no-reload",
            "--bin",
            &mux_bin().display().to_string(),
            "--tmux-bin",
            &fake_tmux.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(rep.status.success());
    let rc_after = fs::read_to_string(&tmux_rc).unwrap();
    assert!(
        rc_after.contains("bind-key s run-shell -b"),
        "expected default `s` binding, not user's `r`:\n{rc_after}"
    );
    assert!(
        !rc_after.contains("bind-key r run-shell -b"),
        "repair must not adopt unrelated user binding:\n{rc_after}"
    );
}

#[test]
fn doctor_warns_on_relative_tmux_source_file_includes() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let xdg = home.join(".config");

    let fake_tmux = dir.path().join("tmux");
    fs::write(&fake_tmux, "#!/bin/sh\necho 'tmux 3.4'\n").unwrap();
    fs::set_permissions(&fake_tmux, fs::Permissions::from_mode(0o755)).unwrap();

    fs::write(home.join(".tmux.conf"), "source-file keymaps.conf\n").unwrap();
    let helper = xdg.join("tmux-session-manager/tmux.conf");
    fs::create_dir_all(helper.parent().unwrap()).unwrap();
    fs::write(
        &helper,
        format!("set -gq @mux-toggle \"'{}' toggle\"\n", mux_bin().display()),
    )
    .unwrap();

    let doc = Command::new(mux_bin())
        .args([
            "doctor",
            "tmux",
            "--tmux-bin",
            &fake_tmux.display().to_string(),
        ])
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", &xdg)
        .output()
        .unwrap();
    assert!(doc.status.success());
    let doc_out = String::from_utf8_lossy(&doc.stdout);
    assert!(
        doc_out.contains("relative source-file include"),
        "expected relative include warning:\n{doc_out}"
    );
}
