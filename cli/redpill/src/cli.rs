//! Command-line parsing, duration parsing, and invocation-mode resolution.

use crate::font_size::{parse_font_size, FontSizeSpec};
use crate::theme::{default_theme_color, supports_truecolor, MatrixColor};
use clap::{ArgAction, Parser};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvokedAs {
    Redpill,
    MatrixNap,
    Powernap,
}

impl InvokedAs {
    pub fn from_arg0(arg0: &str) -> Self {
        let base = Path::new(arg0)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        match base {
            "matrix-nap" => Self::MatrixNap,
            "powernap" => Self::Powernap,
            _ => Self::Redpill,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Redpill => "redpill",
            Self::MatrixNap => "matrix-nap",
            Self::Powernap => "powernap",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoldMode {
    Occasional,
    All,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharsetPreference {
    Auto,
    Japanese,
    Ascii,
    Lambda,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShimmerMode {
    /// Subtle movie-style trail glyph shimmer (default).
    Subtle,
    /// Lively trail glyph mutation (`-k` / `--changes`).
    Intense,
    /// Classic stationary trail glyphs (`--static` / `--no-changes`).
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunMode {
    Matrix,
    Powernap,
    Exec(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunConfig {
    pub invoked: InvokedAs,
    pub mode: RunMode,
    pub duration: Option<Duration>,
    pub color: MatrixColor,
    pub rainbow: bool,
    pub bold: BoldMode,
    pub charset: CharsetPreference,
    pub async_scroll: bool,
    pub fractional_speed: bool,
    pub fade: bool,
    pub depth: bool,
    pub flash: bool,
    pub dense: bool,
    pub truecolor: bool,
    pub speed: u8,
    pub old_style: bool,
    pub shimmer: ShimmerMode,
    pub message: Option<String>,
    pub screensaver: bool,
    pub exit_on_mouse: bool,
    pub inhibit: bool,
    pub lock: bool,
    pub keep_display: bool,
    pub font_size: Option<FontSizeSpec>,
}

#[derive(Parser, Debug)]
#[command(
    name = "redpill",
    disable_version_flag = true,
    disable_help_flag = true,
    about = "Matrix-style screensaver and display-off keep-awake CLI"
)]
struct RawArgs {
    /// Duration: <N>[s|m|h|d] (e.g. 30, 10s, 5m, 1h)
    #[arg(value_name = "DURATION")]
    duration: Option<String>,

    /// Matrix color: green, red, blue, white, yellow, cyan, magenta, black
    #[arg(short = 'C', long = "color", value_name = "COLOR")]
    color: Option<String>,

    /// Rainbow color mode
    #[arg(short = 'r', long = "rainbow", action = ArgAction::SetTrue)]
    rainbow: bool,

    /// Temporary terminal font size or delta (e.g. 12, -3, +4); restored on exit
    #[arg(long = "font-size", value_name = "SIZE", allow_hyphen_values = true)]
    font_size: Option<String>,

    /// Use standard ASCII characters instead of auto Japanese katakana
    #[arg(long = "ascii", alias = "no-jp", action = ArgAction::SetTrue)]
    ascii: bool,

    /// Force Japanese half-width katakana characters
    #[arg(short = 'c', long = "jp", action = ArgAction::SetTrue)]
    jp: bool,

    /// Lambda mode (every character is λ)
    #[arg(short = 'm', long = "lambda", action = ArgAction::SetTrue)]
    lambda: bool,

    /// Occasional bold characters (default)
    #[arg(short = 'b', long = "bold", action = ArgAction::SetTrue)]
    bold: bool,

    /// All bold characters
    #[arg(short = 'B', long = "all-bold", action = ArgAction::SetTrue)]
    all_bold: bool,

    /// Disable bold characters
    #[arg(short = 'n', long = "no-bold", action = ArgAction::SetTrue)]
    no_bold: bool,

    /// Synchronous scroll (uniform speed across all columns; default is async)
    #[arg(long = "sync", alias = "no-async", action = ArgAction::SetTrue)]
    sync_scroll: bool,

    /// Use classic 3-tier integer column speeds instead of fractional speeds
    #[arg(
        long = "no-fractional",
        alias = "discrete-speed",
        action = ArgAction::SetTrue
    )]
    no_fractional: bool,

    /// Disable tail brightness fade (flat trail brightness)
    #[arg(long = "no-fade", action = ArgAction::SetTrue)]
    no_fade: bool,

    /// Disable speed-linked depth brightness (uniform column brightness)
    #[arg(long = "no-depth", action = ArgAction::SetTrue)]
    no_depth: bool,

    /// Disable phosphor flash on glyph mutation
    #[arg(long = "no-flash", action = ArgAction::SetTrue)]
    no_flash: bool,

    /// Leave a blank gutter between columns (classic cmatrix spacing; default is dense)
    #[arg(long = "spaced", alias = "no-dense", action = ArgAction::SetTrue)]
    spaced: bool,

    /// Use terminal ANSI 16-color intensity tiers instead of 24-bit RGB gradients
    #[arg(long = "no-truecolor", alias = "ansi", action = ArgAction::SetTrue)]
    no_truecolor: bool,

    /// Scroll speed 0-10 (0 slowest, 10 fastest, default 7)
    #[arg(short = 'u', long = "speed", value_name = "0-10", default_value_t = 7)]
    speed: u8,

    /// Old-style scrolling
    #[arg(short = 'o', long = "old-style", action = ArgAction::SetTrue)]
    old_style: bool,

    /// Lively glyph mutation while scrolling (default is subtle shimmer)
    #[arg(short = 'k', long = "changes", action = ArgAction::SetTrue)]
    changes: bool,

    /// Disable trail glyph shimmer (stationary trails)
    #[arg(long = "static", alias = "no-changes", action = ArgAction::SetTrue)]
    static_trails: bool,

    /// Display a centered banner message over the rain
    #[arg(short = 'M', long = "message", value_name = "TEXT")]
    message: Option<String>,

    /// Exit on any keypress (default)
    #[arg(short = 's', long = "screensaver", action = ArgAction::SetTrue)]
    screensaver: bool,

    /// Stay open on keypresses (exit with q, Esc, or Ctrl+C; enables live keys)
    #[arg(long = "no-screensaver", action = ArgAction::SetTrue)]
    no_screensaver: bool,

    /// Also exit on mouse movement or clicks (for OS idle screensaver launchers)
    #[arg(long = "exit-on-mouse", action = ArgAction::SetTrue)]
    exit_on_mouse: bool,

    /// Run rain without inhibiting system/display sleep (for OS idle screensavers)
    #[arg(long = "no-inhibit", action = ArgAction::SetTrue)]
    no_inhibit: bool,

    /// Lock screen when terminal loses focus or duration expires
    #[arg(long = "lock", action = ArgAction::SetTrue)]
    lock: bool,

    /// Turn off displays while keeping the system awake (powernap mode)
    #[arg(long = "blank", alias = "display-off", action = ArgAction::SetTrue)]
    blank: bool,

    /// Also keep displays awake while running a wrapped command (default: system only)
    #[arg(short = 'd', long = "keep-display", action = ArgAction::SetTrue)]
    keep_display: bool,

    /// Show version information
    #[arg(short = 'V', long = "version", action = ArgAction::SetTrue)]
    version: bool,

    /// Show help information
    #[arg(short = 'h', long = "help", action = ArgAction::SetTrue)]
    help: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CliAction {
    Run(RunConfig),
    Help(String),
    Version(String),
}

pub fn version_line(invoked: InvokedAs) -> String {
    let git = option_env!("GIT_HASH").unwrap_or("unknown");
    format!("{} {} ({git})", invoked.as_str(), env!("CARGO_PKG_VERSION"))
}

pub fn parse_duration(raw: &str) -> Result<Duration, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("duration cannot be empty".into());
    }

    let (digits, mult): (&str, u64) = match trimmed.as_bytes().last() {
        Some(b's' | b'S') => (&trimmed[..trimmed.len() - 1], 1),
        Some(b'm' | b'M') => (&trimmed[..trimmed.len() - 1], 60),
        Some(b'h' | b'H') => (&trimmed[..trimmed.len() - 1], 3_600),
        Some(b'd' | b'D') => (&trimmed[..trimmed.len() - 1], 86_400),
        _ => (trimmed, 1),
    };

    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "invalid duration '{raw}' (expected <N>[s|m|h|d], e.g. 30, 10s, 5m, 1h)"
        ));
    }

    let value: u64 = digits
        .parse()
        .map_err(|_| format!("duration '{raw}' is too large"))?;
    let secs = value
        .checked_mul(mult)
        .ok_or_else(|| format!("duration '{raw}' is too large"))?;
    Ok(Duration::from_secs(secs))
}

pub fn help_text(invoked: InvokedAs, default_color: MatrixColor) -> String {
    match invoked {
        InvokedAs::Powernap => format!(
            "powernap — Turn off displays while keeping the system awake\n\n\
             USAGE:\n  \
               powernap [<duration>] [options]\n\n\
             DURATION:\n  \
               <N>[s|m|h|d]          Keep system awake for at most N seconds (default),\n                        \
                                     minutes, hours, or days (e.g. 30, 10s, 30m, 1h).\n                        \
                                     If omitted, runs until displays wake or Ctrl+C.\n\n\
             OPTIONS:\n  \
               -h, --help            Show this help message and exit\n  \
               -V, --version         Show version information and exit\n\n\
             SUBCOMMANDS:\n  \
               doctor [--json]       Check OS, terminal, lock, font, and update compatibility\n  \
               update [--check]      Update redpill (and powernap/matrix-nap aliases) from GitHub\n\n\
             EXAMPLES:\n  \
               powernap              # Turn off displays and stay awake until wake or Ctrl+C\n  \
               powernap 30m          # Turn off displays and stay awake for up to 30 minutes\n  \
               powernap 2h           # Turn off displays and stay awake for up to 2 hours\n\n\
             Alias for `redpill --blank` ({}).",
            version_line(invoked)
        ),
        InvokedAs::Redpill | InvokedAs::MatrixNap => {
            let name = invoked.as_str();
            format!(
                "{name} — Matrix-style screensaver that keeps your device awake\n\n\
                 USAGE:\n  \
                   {name} [<duration>] [options]\n  \
                   {name} [options] [--] <command> [args...]\n  \
                   {name} powernap [<duration>]\n  \
                   {name} screensaver <install|update|fix|status|uninstall>\n  \
                   {name} doctor [--json]\n  \
                   {name} update [--check] [--version VER] [--force]\n\n\
                 DURATION:\n  \
                   <N>[s|m|h|d]          Run for N seconds (default), minutes, hours, or days\n                        \
                                         Examples: 30, 10s, 5m, 1h\n\n\
                 OPTIONS:\n  \
                   -C, --color <color>   Matrix color: green, red, blue, white, yellow, cyan,\n                        \
                                         magenta, black (default: {default_color})\n  \
                   -r, --rainbow         Rainbow color mode\n  \
                   --font-size <size>    Temporary terminal font size or delta (e.g. 12, -3, +4);\n                        \
                                         automatically restored on exit\n  \
                   --ascii, --no-jp      Use standard ASCII characters instead of auto Japanese\n  \
                   -c, --jp              Force Japanese half-width katakana characters\n  \
                   -m, --lambda          Lambda mode (λ)\n  \
                   -b, --bold            Occasional bold characters (default)\n  \
                   -B, --all-bold        All bold characters\n  \
                   -n, --no-bold         Disable bold characters\n  \
                   --sync, --no-async    Synchronous scroll (uniform speed across all columns)\n  \
                   --no-fractional, --discrete-speed\n                        \
                                         Use 3-tier discrete column speeds instead of fractional\n  \
                   --no-fade             Disable tail brightness fade (flat trails)\n  \
                   --no-depth            Disable speed-linked depth brightness\n  \
                   --no-flash            Disable phosphor flash when glyphs mutate\n  \
                   --spaced, --no-dense  Leave blank gutters between columns (classic spacing)\n  \
                   --no-truecolor, --ansi\n                        \
                                         Use ANSI palette colors instead of 24-bit RGB shading\n  \
                   -u, --speed <0-10>    Scroll speed: 0 slowest, 10 fastest (default: 7)\n  \
                   -o, --old-style       Old-style scrolling\n  \
                   -k, --changes         Lively glyph mutation while scrolling (default: subtle shimmer)\n  \
                   --static, --no-changes\n                        \
                                         Disable trail glyph shimmer (stationary trails)\n  \
                   -M, --message <text>  Display a centered message over the rain\n  \
                   --no-screensaver      Stay open on keypress (q/Esc/Ctrl+C to exit; live keys)\n  \
                   --exit-on-mouse       Also exit on mouse movement or click (for idle launchers)\n  \
                   --no-inhibit          Run Matrix rain without preventing system/display sleep\n  \
                   --lock                Lock screen on focus loss, timeout, or command completion\n  \
                   -d, --keep-display    Also prevent display sleep when wrapping a command\n  \
                   --blank, --display-off\n                        \
                                         Turn off displays while keeping the system awake (powernap)\n  \
                   -V, --version         Show version information and exit\n  \
                   -h, --help            Show this help message and exit\n\n\
                 EXAMPLES:\n  \
                   {name}                        # Themed Japanese matrix until keypress\n  \
                   {name} 15m --color green      # Green matrix for 15 minutes\n  \
                   {name} --rainbow --lock       # Rainbow matrix; lock when focus changes\n  \
                   {name} 1h --ascii             # Classic ASCII matrix for 1 hour\n  \
                   {name} brew install xyz -y    # Stay awake while running an interactive command\n  \
                   {name} --lock -- cargo test   # Stay awake during command, then lock screen\n  \
                   {name} --blank 30m            # Turn off displays, stay awake for 30 minutes"
            )
        }
    }
}

/// Resolve last-flag-wins precedence for mutually exclusive style flags from raw argv.
fn resolve_bold_mode(argv: &[String], raw: &RawArgs) -> BoldMode {
    let mut mode = BoldMode::Occasional;
    for arg in argv.iter().skip(1) {
        if arg == "--" {
            break;
        }
        match arg.as_str() {
            "-b" | "--bold" => mode = BoldMode::Occasional,
            "-B" | "--all-bold" => mode = BoldMode::All,
            "-n" | "--no-bold" => mode = BoldMode::None,
            s if s.starts_with('-') && !s.starts_with("--") && s.len() > 2 => {
                // Handle combined short flags like -cB or -sb
                for ch in s.chars().skip(1) {
                    match ch {
                        'b' => mode = BoldMode::Occasional,
                        'B' => mode = BoldMode::All,
                        'n' => mode = BoldMode::None,
                        'C' | 'u' | 'M' => break, // takes value
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if !(raw.bold || raw.all_bold || raw.no_bold) {
        BoldMode::Occasional
    } else {
        mode
    }
}

fn resolve_charset(argv: &[String], raw: &RawArgs) -> CharsetPreference {
    let mut pref = CharsetPreference::Auto;
    for arg in argv.iter().skip(1) {
        if arg == "--" {
            break;
        }
        match arg.as_str() {
            "--ascii" | "--no-jp" => pref = CharsetPreference::Ascii,
            "-c" | "--jp" => pref = CharsetPreference::Japanese,
            "-m" | "--lambda" => pref = CharsetPreference::Lambda,
            s if s.starts_with('-') && !s.starts_with("--") && s.len() > 2 => {
                for ch in s.chars().skip(1) {
                    match ch {
                        'c' => pref = CharsetPreference::Japanese,
                        'm' => pref = CharsetPreference::Lambda,
                        'C' | 'u' | 'M' => break,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if !(raw.ascii || raw.jp || raw.lambda) {
        CharsetPreference::Auto
    } else {
        pref
    }
}

fn resolve_shimmer(argv: &[String], raw: &RawArgs) -> ShimmerMode {
    let mut mode = ShimmerMode::Subtle;
    for arg in argv.iter().skip(1) {
        if arg == "--" {
            break;
        }
        match arg.as_str() {
            "-k" | "--changes" => mode = ShimmerMode::Intense,
            "--static" | "--no-changes" => mode = ShimmerMode::Off,
            s if s.starts_with('-') && !s.starts_with("--") && s.len() > 2 => {
                for ch in s.chars().skip(1) {
                    match ch {
                        'k' => mode = ShimmerMode::Intense,
                        'C' | 'u' | 'M' => break,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if !(raw.changes || raw.static_trails) {
        ShimmerMode::Subtle
    } else {
        mode
    }
}

fn flag_takes_value(arg: &str) -> bool {
    if matches!(
        arg,
        "-C" | "--color" | "--font-size" | "-u" | "--speed" | "-M" | "--message"
    ) {
        return true;
    }
    // Scan a short-option cluster and stop at the first value-taking option.
    // Only consume the next argv token if nothing is attached after that option
    // (e.g. `-sC green` consumes `green`, whereas `-Mmenu` already has `menu` attached).
    if let Some(cluster) = arg.strip_prefix('-') {
        if !cluster.starts_with('-') && !cluster.is_empty() {
            let mut chars = cluster.chars();
            while let Some(ch) = chars.next() {
                if matches!(ch, 'C' | 'u' | 'M') {
                    return chars.next().is_none();
                }
            }
        }
    }
    false
}

/// Split argv into `(redpill_argv, optional_command)`.
///
/// Supports both explicit `-- <cmd> [args...]` and natural invocation like
/// `redpill brew install xyz -y` or `redpill --lock brew install xyz -y`:
/// once a positional token is not a duration, it and every following token
/// (including flags like `-y` or `--help`) belong verbatim to the child command.
fn split_command_args(argv: &[String]) -> (Vec<String>, Option<Vec<String>>) {
    let mut redpill_args = Vec::with_capacity(argv.len());
    if let Some(arg0) = argv.first() {
        redpill_args.push(arg0.clone());
    }

    let mut i = 1usize;
    let mut saw_duration = false;
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--" {
            let cmd = argv[i + 1..].to_vec();
            return (redpill_args, if cmd.is_empty() { None } else { Some(cmd) });
        }
        if flag_takes_value(arg) {
            redpill_args.push(arg.clone());
            if let Some(val) = argv.get(i + 1) {
                redpill_args.push(val.clone());
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if arg.starts_with('-') {
            redpill_args.push(arg.clone());
            i += 1;
            continue;
        }
        if !saw_duration && parse_duration(arg).is_ok() {
            saw_duration = true;
            redpill_args.push(arg.clone());
            i += 1;
            continue;
        }
        // First non-duration positional argument starts the wrapped command.
        return (redpill_args, Some(argv[i..].to_vec()));
    }

    (redpill_args, None)
}

pub fn parse_cli(argv: &[String]) -> Result<CliAction, String> {
    parse_cli_with_defaults(argv, default_theme_color(), supports_truecolor())
}

pub fn parse_cli_with_default_color(
    argv: &[String],
    default_color: MatrixColor,
) -> Result<CliAction, String> {
    parse_cli_with_defaults(argv, default_color, supports_truecolor())
}

pub fn parse_cli_with_defaults(
    argv: &[String],
    default_color: MatrixColor,
    default_truecolor: bool,
) -> Result<CliAction, String> {
    let invoked = argv
        .first()
        .map(|s| InvokedAs::from_arg0(s))
        .unwrap_or(InvokedAs::Redpill);

    // Support `redpill powernap [<duration>]` as a subcommand alias for `--blank`.
    let mut pre_argv = argv.to_vec();
    let mut forced_powernap = invoked == InvokedAs::Powernap;
    if pre_argv.get(1).map(String::as_str) == Some("powernap") {
        forced_powernap = true;
        pre_argv.remove(1);
    }

    // Only split wrapped commands when not explicitly in powernap mode.
    let (effective_argv, command) = if forced_powernap {
        (pre_argv, None)
    } else {
        split_command_args(&pre_argv)
    };

    let raw = RawArgs::try_parse_from(&effective_argv).map_err(|e| e.to_string())?;

    if raw.help {
        let help_invoked = if forced_powernap && invoked == InvokedAs::Powernap {
            InvokedAs::Powernap
        } else {
            invoked
        };
        return Ok(CliAction::Help(help_text(help_invoked, default_color)));
    }

    if raw.version {
        return Ok(CliAction::Version(version_line(invoked)));
    }

    if raw.speed > 10 {
        return Err(format!("invalid speed '{}' (expected 0-10)", raw.speed));
    }

    let duration = match raw.duration.as_deref() {
        Some(d) => Some(parse_duration(d)?),
        None => None,
    };

    let color = match raw.color.as_deref() {
        Some(c) => MatrixColor::from_str(c)?,
        None => default_color,
    };

    let font_size = match raw.font_size.as_deref() {
        Some(s) => Some(parse_font_size(s)?),
        None => None,
    };

    let mode = if let Some(cmd) = command {
        if raw.blank {
            return Err(
                "--blank cannot be combined with a command (run `redpill <command>` to keep the system awake interactively)".into(),
            );
        }
        if duration.is_some() {
            return Err(
                "cannot combine a duration with a command (use `redpill [--] <command> [args...]`)"
                    .into(),
            );
        }
        RunMode::Exec(cmd)
    } else if forced_powernap || raw.blank {
        if raw.lock {
            return Err("--lock is not supported in powernap/--blank mode".into());
        }
        RunMode::Powernap
    } else {
        RunMode::Matrix
    };

    let bold = resolve_bold_mode(&effective_argv, &raw);
    let charset = resolve_charset(&effective_argv, &raw);
    let shimmer = resolve_shimmer(&effective_argv, &raw);

    // Screensaver mode (exit on any key) is ON by default unless --no-screensaver is given.
    let screensaver = !raw.no_screensaver || raw.screensaver;

    Ok(CliAction::Run(RunConfig {
        invoked,
        mode,
        duration,
        color,
        rainbow: raw.rainbow,
        bold,
        charset,
        async_scroll: !raw.sync_scroll,
        fractional_speed: !raw.no_fractional,
        fade: !raw.no_fade,
        depth: !raw.no_depth,
        flash: !raw.no_flash,
        dense: !raw.spaced,
        truecolor: !raw.no_truecolor && default_truecolor,
        speed: raw.speed,
        old_style: raw.old_style,
        shimmer,
        message: raw.message,
        screensaver,
        exit_on_mouse: raw.exit_on_mouse,
        inhibit: !raw.no_inhibit,
        lock: raw.lock,
        keep_display: raw.keep_display,
        font_size,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("10").unwrap(), Duration::from_secs(10));
        assert_eq!(parse_duration("10s").unwrap(), Duration::from_secs(10));
        assert_eq!(parse_duration("5m").unwrap(), Duration::from_secs(300));
        assert_eq!(parse_duration("1h").unwrap(), Duration::from_secs(3600));
        assert_eq!(parse_duration("2D").unwrap(), Duration::from_secs(172_800));
        assert!(parse_duration("").is_err());
        assert!(parse_duration("5w").is_err());
        assert!(parse_duration("-5s").is_err());
        assert!(parse_duration("abc").is_err());
    }

    #[test]
    fn parses_defaults_and_flags() {
        let CliAction::Run(cfg) =
            parse_cli_with_default_color(&args(&["redpill"]), MatrixColor::Green).unwrap()
        else {
            panic!("expected Run");
        };
        assert_eq!(cfg.invoked, InvokedAs::Redpill);
        assert_eq!(cfg.mode, RunMode::Matrix);
        assert_eq!(cfg.color, MatrixColor::Green);
        assert_eq!(cfg.bold, BoldMode::Occasional);
        assert_eq!(cfg.charset, CharsetPreference::Auto);
        assert!(cfg.async_scroll);
        assert!(cfg.fractional_speed);
        assert!(cfg.fade);
        assert!(cfg.depth);
        assert!(cfg.flash);
        assert!(cfg.dense);
        assert_eq!(cfg.speed, 7);
        assert_eq!(cfg.shimmer, ShimmerMode::Subtle);
        assert!(cfg.screensaver);
        assert!(!cfg.lock);
        assert!(!cfg.rainbow);
    }

    #[test]
    fn parses_negative_font_size_and_matrix_nap_flags() {
        let CliAction::Run(cfg) = parse_cli_with_default_color(
            &args(&[
                "matrix-nap",
                "15m",
                "-C",
                "red",
                "-B",
                "--font-size",
                "-4",
                "--lock",
                "--ascii",
                "-u",
                "2",
                "-o",
            ]),
            MatrixColor::Cyan,
        )
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(cfg.invoked, InvokedAs::MatrixNap);
        assert_eq!(cfg.mode, RunMode::Matrix);
        assert_eq!(cfg.duration, Some(Duration::from_secs(900)));
        assert_eq!(cfg.color, MatrixColor::Red);
        assert_eq!(cfg.bold, BoldMode::All);
        assert_eq!(cfg.font_size, Some(FontSizeSpec::Delta(-4)));
        assert!(cfg.lock);
        assert_eq!(cfg.charset, CharsetPreference::Ascii);
        assert!(cfg.async_scroll);
        assert_eq!(cfg.speed, 2);
        assert!(cfg.old_style);
    }

    #[test]
    fn powernap_invocation_and_subcommand_and_flag() {
        for argv in [
            args(&["powernap", "30m"]),
            args(&["redpill", "powernap", "30m"]),
            args(&["redpill", "--blank", "30m"]),
            args(&["redpill", "30m", "--display-off"]),
        ] {
            let CliAction::Run(cfg) =
                parse_cli_with_default_color(&argv, MatrixColor::Cyan).unwrap()
            else {
                panic!("expected Run for {argv:?}");
            };
            assert_eq!(cfg.mode, RunMode::Powernap);
            assert_eq!(cfg.duration, Some(Duration::from_secs(1800)));
        }
    }

    #[test]
    fn last_bold_flag_wins() {
        let CliAction::Run(cfg) =
            parse_cli_with_default_color(&args(&["redpill", "-B", "-n"]), MatrixColor::Cyan)
                .unwrap()
        else {
            panic!("expected Run");
        };
        assert_eq!(cfg.bold, BoldMode::None);
    }

    #[test]
    fn rejects_out_of_range_speed() {
        assert!(
            parse_cli_with_default_color(&args(&["redpill", "-u", "11"]), MatrixColor::Cyan)
                .is_err()
        );
    }

    #[test]
    fn shimmer_defaults_subtle_and_respects_last_flag() {
        let CliAction::Run(cfg) =
            parse_cli_with_default_color(&args(&["redpill", "--static"]), MatrixColor::Cyan)
                .unwrap()
        else {
            panic!("expected Run");
        };
        assert_eq!(cfg.shimmer, ShimmerMode::Off);

        let CliAction::Run(cfg) =
            parse_cli_with_default_color(&args(&["redpill", "--static", "-k"]), MatrixColor::Cyan)
                .unwrap()
        else {
            panic!("expected Run");
        };
        assert_eq!(cfg.shimmer, ShimmerMode::Intense);

        let CliAction::Run(cfg) = parse_cli_with_default_color(
            &args(&["redpill", "-k", "--no-changes"]),
            MatrixColor::Cyan,
        )
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(cfg.shimmer, ShimmerMode::Off);
    }

    #[test]
    fn sync_flags_disable_async_and_removed_async_flag_is_rejected() {
        for flag in ["--sync", "--no-async"] {
            let CliAction::Run(cfg) =
                parse_cli_with_default_color(&args(&["redpill", flag]), MatrixColor::Cyan).unwrap()
            else {
                panic!("expected Run for {flag}");
            };
            assert!(!cfg.async_scroll, "expected sync mode for {flag}");
        }

        for flag in ["-a", "--async"] {
            assert!(
                parse_cli_with_default_color(&args(&["redpill", flag]), MatrixColor::Cyan).is_err(),
                "expected {flag} to be rejected"
            );
        }
    }

    #[test]
    fn fade_and_truecolor_opt_out_flags() {
        let CliAction::Run(cfg) =
            parse_cli_with_defaults(&args(&["redpill"]), MatrixColor::Green, true).unwrap()
        else {
            panic!("expected Run");
        };
        assert!(cfg.fade);
        assert!(cfg.truecolor);

        let CliAction::Run(cfg) =
            parse_cli_with_defaults(&args(&["redpill"]), MatrixColor::Green, false).unwrap()
        else {
            panic!("expected Run");
        };
        assert!(!cfg.truecolor);

        let CliAction::Run(cfg) = parse_cli_with_defaults(
            &args(&["redpill", "--no-fade", "--no-truecolor"]),
            MatrixColor::Green,
            true,
        )
        .unwrap() else {
            panic!("expected Run");
        };
        assert!(!cfg.fade);
        assert!(!cfg.truecolor);

        let CliAction::Run(cfg) =
            parse_cli_with_defaults(&args(&["redpill", "--ansi"]), MatrixColor::Green, true)
                .unwrap()
        else {
            panic!("expected Run");
        };
        assert!(cfg.fade);
        assert!(cfg.depth);
        assert!(!cfg.truecolor);

        let CliAction::Run(cfg) =
            parse_cli_with_default_color(&args(&["redpill", "--no-depth"]), MatrixColor::Green)
                .unwrap()
        else {
            panic!("expected Run");
        };
        assert!(!cfg.depth);

        for flag in ["--no-fractional", "--discrete-speed"] {
            let CliAction::Run(cfg) =
                parse_cli_with_default_color(&args(&["redpill", flag]), MatrixColor::Green)
                    .unwrap()
            else {
                panic!("expected Run for {flag}");
            };
            assert!(!cfg.fractional_speed, "expected discrete mode for {flag}");
        }

        let CliAction::Run(cfg) =
            parse_cli_with_default_color(&args(&["redpill", "--no-flash"]), MatrixColor::Green)
                .unwrap()
        else {
            panic!("expected Run");
        };
        assert!(!cfg.flash);

        for flag in ["--spaced", "--no-dense"] {
            let CliAction::Run(cfg) =
                parse_cli_with_default_color(&args(&["redpill", flag]), MatrixColor::Green)
                    .unwrap()
            else {
                panic!("expected Run for {flag}");
            };
            assert!(!cfg.dense, "expected spaced layout for {flag}");
        }
    }

    #[test]
    fn rejects_lock_in_powernap_mode() {
        assert!(
            parse_cli_with_default_color(&args(&["powernap", "--lock"]), MatrixColor::Cyan)
                .is_err()
        );
        assert!(parse_cli_with_default_color(
            &args(&["redpill", "--blank", "--lock"]),
            MatrixColor::Cyan
        )
        .is_err());
    }

    #[test]
    fn parses_wrapped_command_with_and_without_separator() {
        let CliAction::Run(cfg) = parse_cli_with_default_color(
            &args(&["redpill", "brew", "install", "xyz", "-y"]),
            MatrixColor::Cyan,
        )
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(
            cfg.mode,
            RunMode::Exec(args(&["brew", "install", "xyz", "-y"]))
        );
        assert!(!cfg.keep_display);
        assert!(!cfg.lock);

        let CliAction::Run(cfg) = parse_cli_with_default_color(
            &args(&[
                "redpill",
                "-d",
                "--lock",
                "cargo",
                "test",
                "--",
                "--nocapture",
            ]),
            MatrixColor::Cyan,
        )
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(
            cfg.mode,
            RunMode::Exec(args(&["cargo", "test", "--", "--nocapture"]))
        );
        assert!(cfg.keep_display);
        assert!(cfg.lock);

        // Explicit `--` lets even `--help` or duration-like tokens go to the command.
        let CliAction::Run(cfg) = parse_cli_with_default_color(
            &args(&["redpill", "--", "brew", "--help"]),
            MatrixColor::Cyan,
        )
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(cfg.mode, RunMode::Exec(args(&["brew", "--help"])));

        // Attached short-option value ending in 'u'/'C'/'M' must not consume the command.
        let CliAction::Run(cfg) = parse_cli_with_default_color(
            &args(&["redpill", "-Mmenu", "echo", "hello"]),
            MatrixColor::Cyan,
        )
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(cfg.message.as_deref(), Some("menu"));
        assert_eq!(cfg.mode, RunMode::Exec(args(&["echo", "hello"])));
    }

    #[test]
    fn rejects_blank_or_duration_combined_with_command() {
        assert!(parse_cli_with_default_color(
            &args(&["redpill", "--blank", "brew", "install", "xyz"]),
            MatrixColor::Cyan,
        )
        .is_err());

        assert!(parse_cli_with_default_color(
            &args(&["redpill", "10m", "brew", "install", "xyz"]),
            MatrixColor::Cyan,
        )
        .is_err());
    }
}
