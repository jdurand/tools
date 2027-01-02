use anyhow::{anyhow, bail, Result};
use crossterm::{
    cursor,
    event::{
        self, DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture,
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
    },
    execute,
    style::{Attribute, SetAttribute},
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use redpill::{
    cli::{parse_cli, BoldMode, CliAction, InvokedAs, RunConfig, RunMode, ShimmerMode},
    doctor,
    exec::run_exec,
    font_size::FontSizeGuard,
    inhibitor::{InhibitMode, InhibitorGuard},
    lock::{trigger_lock, FocusMonitor},
    matrix::{Charset, MatrixField, MatrixOptions},
    powernap::run_powernap,
    screensaver,
    theme::{probe_terminal_colors, MatrixColor, TerminalColors},
    update,
};
use std::io::{self, BufWriter, IsTerminal};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct TerminalGuard {
    focus_events: bool,
    mouse_capture: bool,
    active: bool,
}

impl TerminalGuard {
    fn enter(focus_events: bool, mouse_capture: bool) -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let mut stdout = io::stdout();
        let res = (|| -> io::Result<()> {
            execute!(stdout, EnterAlternateScreen, cursor::Hide)?;
            if focus_events {
                execute!(stdout, EnableFocusChange)?;
            }
            if mouse_capture {
                execute!(stdout, EnableMouseCapture)?;
            }
            Ok(())
        })();
        if let Err(e) = res {
            let _ = execute!(
                stdout,
                DisableMouseCapture,
                DisableFocusChange,
                cursor::Show,
                LeaveAlternateScreen
            );
            let _ = terminal::disable_raw_mode();
            return Err(e);
        }
        Ok(Self {
            focus_events,
            mouse_capture,
            active: true,
        })
    }

    fn leave(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut stdout = io::stdout();
        let _ = execute!(stdout, SetAttribute(Attribute::Reset));
        if self.mouse_capture {
            let _ = execute!(stdout, DisableMouseCapture);
        }
        if self.focus_events {
            let _ = execute!(stdout, DisableFocusChange);
        }
        let _ = execute!(stdout, cursor::Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.leave();
    }
}

struct SignalFlags {
    int_or_term: Arc<AtomicBool>,
    hup: Arc<AtomicBool>,
}

impl SignalFlags {
    fn any(&self) -> bool {
        self.int_or_term.load(Ordering::Relaxed) || self.hup.load(Ordering::Relaxed)
    }
}

fn register_signals() -> SignalFlags {
    let int_or_term = Arc::new(AtomicBool::new(false));
    let hup = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            let _ = signal_hook::flag::register(sig, Arc::clone(&int_or_term));
        }
        let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::clone(&hup));
    }
    SignalFlags { int_or_term, hup }
}

fn handle_interactive_key(field: &mut MatrixField, key: KeyEvent) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
    {
        return true;
    }
    match key.code {
        KeyCode::Char('q' | 'Q') | KeyCode::Esc => return true,
        KeyCode::Char(d @ '0'..='9') => {
            field.opts.speed = (d as u8) - b'0';
        }
        KeyCode::Char('a') => field.toggle_async(),
        KeyCode::Char('f') => field.opts.fade = !field.opts.fade,
        KeyCode::Char('d') => field.opts.depth = !field.opts.depth,
        KeyCode::Char('w') => field.toggle_dense(),
        KeyCode::Char('b') => field.opts.bold = BoldMode::Occasional,
        KeyCode::Char('B') => field.opts.bold = BoldMode::All,
        KeyCode::Char('n') => field.opts.bold = BoldMode::None,
        KeyCode::Char('k') => {
            field.opts.shimmer = match field.opts.shimmer {
                ShimmerMode::Subtle => ShimmerMode::Intense,
                ShimmerMode::Intense => ShimmerMode::Off,
                ShimmerMode::Off => ShimmerMode::Subtle,
            };
        }
        KeyCode::Char('r') => field.opts.rainbow = !field.opts.rainbow,
        KeyCode::Char('!') => {
            field.opts.rainbow = false;
            field.opts.color = MatrixColor::Red;
        }
        KeyCode::Char('@') => {
            field.opts.rainbow = false;
            field.opts.color = MatrixColor::Green;
        }
        KeyCode::Char('#') => {
            field.opts.rainbow = false;
            field.opts.color = MatrixColor::Yellow;
        }
        KeyCode::Char('$') => {
            field.opts.rainbow = false;
            field.opts.color = MatrixColor::Blue;
        }
        KeyCode::Char('%') => {
            field.opts.rainbow = false;
            field.opts.color = MatrixColor::Magenta;
        }
        KeyCode::Char('^') => {
            field.opts.rainbow = false;
            field.opts.color = MatrixColor::Cyan;
        }
        KeyCode::Char('&') => {
            field.opts.rainbow = false;
            field.opts.color = MatrixColor::White;
        }
        KeyCode::Char(')') => {
            field.opts.rainbow = false;
            field.opts.color = MatrixColor::Black;
        }
        KeyCode::Char('p' | 'P' | ' ') => field.paused = !field.paused,
        _ => {}
    }
    false
}

fn run_matrix(cfg: &RunConfig, signals: &SignalFlags) -> Result<()> {
    if !io::stdout().is_terminal() {
        bail!("stdout is not a terminal");
    }

    let mut inhibitor = if cfg.inhibit {
        let guard = InhibitorGuard::start(
            InhibitMode::DisplayAndSystem,
            cfg.duration,
            cfg.invoked.as_str(),
        );
        if guard.active_adapters().is_empty() {
            bail!("could not start any sleep inhibitor");
        }
        Some(guard)
    } else {
        None
    };

    let mut font_guard = match cfg.font_size {
        Some(spec) => FontSizeGuard::apply(spec),
        None => FontSizeGuard::none(),
    };

    let mut focus_monitor = if cfg.lock {
        Some(FocusMonitor::start())
    } else {
        None
    };

    let mut term = TerminalGuard::enter(cfg.lock, cfg.exit_on_mouse)?;
    let terminal_colors = if cfg.truecolor {
        probe_terminal_colors()
    } else {
        TerminalColors::default()
    };
    let mut focus_lost = false;
    let mut loop_err: Option<anyhow::Error> = None;

    let init_result = (|| -> Result<()> {
        let (cols, rows) = terminal::size()?;
        let opts = MatrixOptions {
            color: cfg.color,
            rainbow: cfg.rainbow,
            bold: cfg.bold,
            charset: Charset::resolve(cfg.charset),
            async_scroll: cfg.async_scroll,
            fractional_speed: cfg.fractional_speed,
            fade: cfg.fade,
            depth: cfg.depth,
            flash: cfg.flash,
            dense: cfg.dense,
            truecolor: cfg.truecolor,
            terminal_colors,
            speed: cfg.speed,
            old_style: cfg.old_style,
            shimmer: cfg.shimmer,
            message: cfg.message.clone(),
        };

        let mut field = MatrixField::new(cols, rows, opts);
        let mut out = BufWriter::new(io::stdout());
        field.full_clear(&mut out)?;

        let start = Instant::now();
        let mut next_frame = Instant::now();

        loop {
            if signals.any() {
                break;
            }
            if let Some(dur) = cfg.duration {
                if start.elapsed() >= dur {
                    break;
                }
            }
            if let Some(guard) = inhibitor.as_mut() {
                if !guard.is_alive() {
                    return Err(anyhow!("sleep inhibitor exited unexpectedly"));
                }
            }
            if let Some(mon) = focus_monitor.as_ref() {
                if mon.focus_lost() {
                    focus_lost = true;
                    break;
                }
            }

            let now = Instant::now();
            if now >= next_frame {
                field.step();
                field.render_diff(&mut out)?;
                next_frame = now + field.frame_interval();
            }

            let mut wait = next_frame.saturating_duration_since(Instant::now());
            if let Some(dur) = cfg.duration {
                let remaining = dur.saturating_sub(start.elapsed());
                if remaining < wait {
                    wait = remaining;
                }
            }
            // Cap poll interval so signal and focus checks remain crisp even at -u 0.
            let poll_dur = wait.min(Duration::from_millis(50));

            if event::poll(poll_dur)? {
                match event::read()? {
                    Event::Resize(new_cols, new_rows) => {
                        field.resize(new_cols, new_rows);
                        field.full_clear(&mut out)?;
                        field.render_diff(&mut out)?;
                    }
                    Event::FocusLost if cfg.lock => {
                        focus_lost = true;
                        break;
                    }
                    Event::Mouse(mouse)
                        if cfg.exit_on_mouse
                            && start.elapsed() >= Duration::from_millis(400)
                            && matches!(
                                mouse.kind,
                                MouseEventKind::Moved
                                    | MouseEventKind::Down(_)
                                    | MouseEventKind::Drag(_)
                            ) =>
                    {
                        break;
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        if cfg.screensaver {
                            break;
                        }
                        if handle_interactive_key(&mut field, key) {
                            break;
                        }
                        field.recompose();
                        field.render_diff(&mut out)?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    })();

    if let Err(err) = init_result {
        loop_err = Some(err);
    }

    // Always restore terminal, stop focus monitor, safely reset font size, and
    // release the inhibitor before locking — even on SIGHUP or terminal errors.
    term.leave();
    if let Some(mut mon) = focus_monitor.take() {
        mon.stop();
    }
    font_guard.reset_if_safe(focus_lost);
    if let Some(mut guard) = inhibitor.take() {
        guard.stop();
    }

    let lock_res = if cfg.lock { trigger_lock() } else { Ok(()) };

    if let Some(err) = loop_err {
        if let Err(lock_err) = lock_res {
            eprintln!("{}: {lock_err}", cfg.invoked.as_str());
        }
        return Err(err);
    }
    lock_res
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();

    if let Some(res) = update::parse_update(&argv) {
        return match res {
            Ok(update::UpdateCommand::Help) => {
                println!("{}", update::help_text());
                ExitCode::SUCCESS
            }
            Ok(update::UpdateCommand::Run(req)) => ExitCode::from(update::run_update(req) as u8),
            Err(msg) => {
                eprintln!("{}: {msg}", update::invoked_name());
                ExitCode::from(2)
            }
        };
    }

    if let Some(res) = doctor::parse_doctor(&argv) {
        let invoked = argv
            .first()
            .map(|s| InvokedAs::from_arg0(s))
            .unwrap_or(InvokedAs::Redpill);
        return match res {
            Ok(doctor::DoctorCommand::Help) => {
                println!("{}", doctor::help_text(invoked));
                ExitCode::SUCCESS
            }
            Ok(doctor::DoctorCommand::Run(opts)) => {
                ExitCode::from(doctor::run_doctor(invoked, opts) as u8)
            }
            Err(msg) => {
                eprintln!("{}: {msg}", invoked.as_str());
                ExitCode::from(2)
            }
        };
    }

    if let Some(res) = screensaver::parse_screensaver(&argv) {
        let invoked = argv
            .first()
            .map(|s| InvokedAs::from_arg0(s))
            .unwrap_or(InvokedAs::Redpill);
        return match res {
            Ok(screensaver::ScreensaverCommand::Help) => {
                println!("{}", screensaver::help_text(invoked));
                ExitCode::SUCCESS
            }
            Ok(screensaver::ScreensaverCommand::Run(req)) => {
                ExitCode::from(screensaver::run_screensaver(invoked, req) as u8)
            }
            Err(msg) => {
                eprintln!("{}: {msg}", invoked.as_str());
                ExitCode::from(2)
            }
        };
    }

    let action = match parse_cli(&argv) {
        Ok(action) => action,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };

    match action {
        CliAction::Help(text) | CliAction::Version(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        CliAction::Run(cfg) => {
            if let RunMode::Exec(cmd) = &cfg.mode {
                let inhibit_mode = if cfg.keep_display {
                    InhibitMode::DisplayAndSystem
                } else {
                    InhibitMode::SystemOnly
                };
                let outcome = run_exec(
                    cmd,
                    inhibit_mode,
                    cfg.invoked.as_str(),
                    cfg.invoked.as_str(),
                );
                let mut exit_code = outcome.exit_code;
                if cfg.lock && outcome.completed_normally {
                    if let Err(err) = trigger_lock() {
                        eprintln!("{}: {err}", cfg.invoked.as_str());
                        if exit_code == 0 {
                            exit_code = 1;
                        }
                    }
                }
                update::print_cached_notice();
                return ExitCode::from((exit_code & 0xff) as u8);
            }

            let signals = register_signals();
            let result = match cfg.mode {
                RunMode::Matrix => run_matrix(&cfg, &signals),
                RunMode::Powernap => {
                    let stop = Arc::new(AtomicBool::new(false));
                    #[cfg(unix)]
                    {
                        for sig in [
                            signal_hook::consts::SIGINT,
                            signal_hook::consts::SIGTERM,
                            signal_hook::consts::SIGHUP,
                        ] {
                            let _ = signal_hook::flag::register(sig, Arc::clone(&stop));
                        }
                    }
                    run_powernap(cfg.duration, cfg.invoked.as_str(), stop)
                }
                RunMode::Exec(_) => unreachable!(),
            };
            update::print_cached_notice();
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("{}: {err}", cfg.invoked.as_str());
                    ExitCode::FAILURE
                }
            }
        }
    }
}
