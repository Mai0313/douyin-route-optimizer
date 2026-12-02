//! Terminal palette and OSC 10/11 blended color theme support for the TUI.

use std::env;
use std::io::IsTerminal;

use ratatui::style::Color;

/// 8-bit RGB color triple.
pub type Rgb = (u8, u8, u8);

/// Semantic color palette resolved from terminal foreground/background colors.
///
/// All TUI widgets pull colors from `Theme` by semantic role so the interface
/// remains restrained and adapts smoothly across dark and light terminals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub bg: Color,
    pub fg: Color,
    pub surface: Color,
    pub border: Color,
    pub dim: Color,
    pub accent: Color,
    pub selected_bg: Color,
    pub pill_bg: Color,
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
    pub is_light: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark_fallback()
    }
}

impl Theme {
    /// Restrained dark fallback palette (blended against Catppuccin Mocha `#1e1e2e`).
    pub fn dark_fallback() -> Self {
        Self::from_terminal_rgb((205, 214, 244), (30, 30, 46))
    }

    /// Restrained light fallback palette (blended against soft paper `#f5f6fa`).
    pub fn light_fallback() -> Self {
        Self::from_terminal_rgb((36, 41, 54), (245, 246, 250))
    }

    /// Derives a blended semantic palette from terminal foreground and background RGB values.
    ///
    /// Keeps `bg` and `fg` as `Color::Reset` so native terminal background and
    /// transparency stay intact while borders, muted text, and selection highlights
    /// harmonize with the host terminal's actual colors.
    pub fn from_terminal_rgb(fg: (u8, u8, u8), bg: (u8, u8, u8)) -> Self {
        let is_light = perceived_luminance(bg) > 140.0;

        let accent_rgb = if is_light {
            (47, 102, 204)
        } else {
            (137, 180, 250)
        };
        let good_rgb = if is_light {
            (29, 122, 69)
        } else {
            (166, 227, 161)
        };
        let warn_rgb = if is_light {
            (168, 107, 0)
        } else {
            (249, 226, 175)
        };
        let bad_rgb = if is_light {
            (196, 48, 74)
        } else {
            (243, 139, 168)
        };

        let surface_rgb = blend_rgb(bg, fg, 0.06);
        let border_rgb = blend_rgb(bg, fg, 0.22);
        let dim_rgb = blend_rgb(bg, fg, 0.45);
        let selected_rgb = blend_rgb(bg, accent_rgb, 0.16);
        let pill_rgb = blend_rgb(bg, accent_rgb, 0.12);

        Self {
            bg: Color::Reset,
            fg: Color::Reset,
            surface: to_color(surface_rgb),
            border: to_color(border_rgb),
            dim: to_color(dim_rgb),
            accent: to_color(accent_rgb),
            selected_bg: to_color(selected_rgb),
            pill_bg: to_color(pill_rgb),
            good: to_color(good_rgb),
            warn: to_color(warn_rgb),
            bad: to_color(bad_rgb),
            is_light,
        }
    }
}

/// Probes the host terminal for OSC 10 (foreground) and OSC 11 (background) colors
/// with a short ~50ms timeout, falling back safely to environment hints or defaults.
///
/// Automatically skips terminal I/O during tests or when stdin/stdout is not a TTY.
pub fn probe_theme() -> Theme {
    if cfg!(test)
        || env::var_os("NO_COLOR").is_some()
        || env::var("TERM").is_ok_and(|t| t == "dumb")
        || !std::io::stdin().is_terminal()
        || !std::io::stdout().is_terminal()
    {
        return fallback_from_env();
    }

    if let Some((fg, bg)) = probe_osc_10_11() {
        return Theme::from_terminal_rgb(fg, bg);
    }

    fallback_from_env()
}

fn fallback_from_env() -> Theme {
    if let Ok(value) = env::var("COLORFGBG")
        && let Some(is_light) = parse_colorfgbg_is_light(&value)
    {
        return if is_light {
            Theme::light_fallback()
        } else {
            Theme::dark_fallback()
        };
    }
    Theme::dark_fallback()
}

fn parse_colorfgbg_is_light(value: &str) -> Option<bool> {
    let bg_code: u8 = value.rsplit(';').next()?.trim().parse().ok()?;
    Some(bg_code == 7 || bg_code >= 15)
}

fn perceived_luminance((r, g, b): (u8, u8, u8)) -> f32 {
    0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)
}

fn blend_rgb(base: (u8, u8, u8), over: (u8, u8, u8), alpha: f32) -> (u8, u8, u8) {
    let mix = |b: u8, o: u8| -> u8 {
        let v = f32::from(b) * (1.0 - alpha) + f32::from(o) * alpha;
        v.round().clamp(0.0, 255.0) as u8
    };
    (
        mix(base.0, over.0),
        mix(base.1, over.1),
        mix(base.2, over.2),
    )
}

fn to_color((r, g, b): (u8, u8, u8)) -> Color {
    Color::Rgb(r, g, b)
}

/// Parses a complete, terminated OSC 10 or OSC 11 RGB response
/// (`\x1b]10;rgb:RRRR/GGGG/BBBB\x07` or ST-terminated `\x1b\\`).
///
/// Unterminated or partial replies return `None` so chunked terminal reads never
/// mis-scale channels or exit before draining the full escape sequence.
pub fn parse_osc_rgb(response: &str, code: u8) -> Option<Rgb> {
    let prefix = format!("]{code};rgb:");
    let start = response.find(&prefix)? + prefix.len();
    let tail = &response[start..];
    let end = tail
        .find('\x07')
        .into_iter()
        .chain(tail.find("\x1b\\"))
        .min()?;
    let payload = &tail[..end];
    let mut parts = payload.split('/');
    let r = parse_osc_channel(parts.next()?)?;
    let g = parse_osc_channel(parts.next()?)?;
    let b = parse_osc_channel(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((r, g, b))
}

/// Returns `true` when `response` contains a complete CSI DA1 reply (`\x1b[?...c` or `\x1b[...c`).
pub fn has_complete_da1_response(response: &str) -> bool {
    let mut rest = response;
    while let Some(pos) = rest.find("\x1b[") {
        let after = &rest[pos + 2..];
        let params = after.strip_prefix('?').unwrap_or(after);
        let mut seen_digit = false;
        for ch in params.chars() {
            if ch.is_ascii_digit() {
                seen_digit = true;
            } else if ch == ';' {
                continue;
            } else if ch == 'c' && seen_digit {
                return true;
            } else {
                break;
            }
        }
        rest = after;
    }
    false
}

/// Evaluates accumulated probe bytes after sending `OSC 10 + OSC 11 + DA1`.
///
/// Returns `(done_reading, parsed_colors)`. `done_reading` becomes `true` once the
/// trailing DA1 reply is complete so all preceding OSC replies have been fully drained
/// and no unread tail bytes remain on stdin for the TUI event loop.
pub fn evaluate_osc_probe_buffer(response: &str) -> (bool, Option<(Rgb, Rgb)>) {
    let colors = match (parse_osc_rgb(response, 10), parse_osc_rgb(response, 11)) {
        (Some(fg), Some(bg)) => Some((fg, bg)),
        _ => None,
    };
    let done = has_complete_da1_response(response);
    (done, colors)
}

fn parse_osc_channel(hex: &str) -> Option<u8> {
    let trimmed = hex.trim();
    if trimmed.is_empty() || trimmed.len() > 4 {
        return None;
    }
    let val = u32::from_str_radix(trimmed, 16).ok()?;
    let max = (1u32 << (trimmed.len() * 4)) - 1;
    let scaled = ((val * 255) + (max / 2)) / max;
    u8::try_from(scaled).ok()
}

#[cfg(target_os = "macos")]
fn probe_osc_10_11() -> Option<(Rgb, Rgb)> {
    use std::fs::OpenOptions;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};

    struct RawModeGuard;
    impl Drop for RawModeGuard {
        fn drop(&mut self) {
            let _ = disable_raw_mode();
        }
    }

    let mut tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    enable_raw_mode().ok()?;
    let _guard = RawModeGuard;

    tty.write_all(b"\x1b]10;?\x07\x1b]11;?\x07\x1b[c").ok()?;
    tty.flush().ok()?;

    let fd = tty.as_raw_fd();
    let deadline = Instant::now() + Duration::from_millis(50);
    let mut buf = Vec::with_capacity(128);
    let mut tmp = [0u8; 64];

    while Instant::now() < deadline {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .clamp(1, 50) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid pointer to a single `pollfd` struct for the duration of `poll`.
        let ready = unsafe { libc::poll(&mut pfd, 1, remaining) };
        if ready <= 0 {
            break;
        }
        if (pfd.revents & libc::POLLIN) != 0 {
            match tty.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    let text = String::from_utf8_lossy(&buf);
                    let (done, colors) = evaluate_osc_probe_buffer(&text);
                    if done {
                        return colors;
                    }
                }
                Err(_) => break,
            }
        }
    }

    let text = String::from_utf8_lossy(&buf);
    evaluate_osc_probe_buffer(&text).1
}

#[cfg(windows)]
fn probe_osc_10_11() -> Option<(Rgb, Rgb)> {
    use std::io::{self, Write};
    use std::time::{Duration, Instant};

    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
        STD_INPUT_HANDLE,
    };
    use windows::Win32::System::Threading::WaitForSingleObject;

    // Only query OSC 10/11 in modern VT-capable Windows terminals (Windows Terminal, WezTerm, etc.).
    if env::var_os("WT_SESSION").is_none() && env::var_os("TERM_PROGRAM").is_none() {
        return None;
    }

    struct RawModeGuard;
    impl Drop for RawModeGuard {
        fn drop(&mut self) {
            let _ = disable_raw_mode();
        }
    }

    // SAFETY: `GetStdHandle(STD_INPUT_HANDLE)` is thread-safe and returns a non-owned console handle.
    let stdin_handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) }.ok()?;
    enable_raw_mode().ok()?;
    let _guard = RawModeGuard;

    let mut stdout = io::stdout();
    stdout.write_all(b"\x1b]10;?\x07\x1b]11;?\x07\x1b[c").ok()?;
    stdout.flush().ok()?;

    let deadline = Instant::now() + Duration::from_millis(50);
    let mut text = String::with_capacity(128);
    let mut records = [INPUT_RECORD::default(); 32];

    while Instant::now() < deadline {
        let remaining_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .clamp(1, 50) as u32;
        // SAFETY: `stdin_handle` is a valid console input handle returned by `GetStdHandle`.
        let wait = unsafe { WaitForSingleObject(stdin_handle, remaining_ms) };
        if wait != WAIT_OBJECT_0 {
            break;
        }

        let mut available = 0u32;
        // SAFETY: `stdin_handle` is valid and `available` is a valid writable `u32`.
        if unsafe { GetNumberOfConsoleInputEvents(stdin_handle, &mut available) }.is_err()
            || available == 0
        {
            break;
        }

        let mut read_count = 0u32;
        let to_read = (available as usize).min(records.len());
        // SAFETY: `records[..to_read]` is a valid slice of initialized `INPUT_RECORD`s.
        if unsafe { ReadConsoleInputW(stdin_handle, &mut records[..to_read], &mut read_count) }
            .is_err()
        {
            break;
        }

        for rec in &records[..read_count as usize] {
            if u32::from(rec.EventType) == KEY_EVENT {
                // SAFETY: `rec.EventType == KEY_EVENT` guarantees `Event.KeyEvent` is active.
                let key = unsafe { rec.Event.KeyEvent };
                if key.bKeyDown.as_bool() {
                    // SAFETY: Reading `UnicodeChar` from `KEY_EVENT_RECORD.uChar` is valid for W API.
                    let ch_u16 = unsafe { key.uChar.UnicodeChar };
                    if ch_u16 != 0
                        && let Some(ch) = char::from_u32(u32::from(ch_u16))
                    {
                        text.push(ch);
                    }
                }
            }
        }

        let (done, colors) = evaluate_osc_probe_buffer(&text);
        if done {
            return colors;
        }
    }

    evaluate_osc_probe_buffer(&text).1
}

#[cfg(not(any(target_os = "macos", windows)))]
fn probe_osc_10_11() -> Option<(Rgb, Rgb)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blends_dark_and_light_palettes_without_overwriting_terminal_bg_fg() {
        let dark = Theme::from_terminal_rgb((205, 214, 244), (30, 30, 46));
        assert!(!dark.is_light);
        assert_eq!(dark.bg, Color::Reset);
        assert_eq!(dark.fg, Color::Reset);
        assert_ne!(dark.border, dark.dim);
        assert_ne!(dark.selected_bg, Color::Reset);

        let light = Theme::from_terminal_rgb((36, 41, 54), (245, 246, 250));
        assert!(light.is_light);
        assert_eq!(light.bg, Color::Reset);
        assert_eq!(light.fg, Color::Reset);
        assert_ne!(light.accent, dark.accent);
    }

    #[test]
    fn parses_osc_10_and_11_responses_in_bel_and_st_formats() {
        let bel = "\x1b]10;rgb:cdcd/d6d6/f4f4\x07\x1b]11;rgb:1e1e/1e1e/2e2e\x07";
        assert_eq!(parse_osc_rgb(bel, 10), Some((0xcd, 0xd6, 0xf4)));
        assert_eq!(parse_osc_rgb(bel, 11), Some((0x1e, 0x1e, 0x2e)));

        let st = "\x1b]10;rgb:24/29/36\x1b\\\x1b]11;rgb:ff/ff/ff\x1b\\";
        assert_eq!(parse_osc_rgb(st, 10), Some((0x24, 0x29, 0x36)));
        assert_eq!(parse_osc_rgb(st, 11), Some((0xff, 0xff, 0xff)));

        assert_eq!(parse_osc_rgb("garbage", 10), None);
    }

    #[test]
    fn rejects_unterminated_and_handles_chunked_osc_plus_da1_replies() {
        // Unterminated partial reply must return None instead of mis-scaling partial hex digits.
        assert_eq!(parse_osc_rgb("\x1b]11;rgb:1e1e/1e1e/2", 11), None);
        // Incomplete ST terminator (missing trailing backslash) must also return None.
        assert_eq!(parse_osc_rgb("\x1b]11;rgb:1e/1e/2e\x1b", 11), None);

        // Simulate split terminal reads arriving across 4 chunks.
        let mut buf = String::new();
        buf.push_str("\x1b]10;rgb:cdcd/d6d6/f4f4\x07");
        assert_eq!(evaluate_osc_probe_buffer(&buf), (false, None));

        buf.push_str("\x1b]11;rgb:1e1e/1e1e/2e");
        assert_eq!(evaluate_osc_probe_buffer(&buf), (false, None));

        buf.push_str("2e\x07\x1b[?62;");
        assert_eq!(
            evaluate_osc_probe_buffer(&buf),
            (false, Some(((0xcd, 0xd6, 0xf4), (0x1e, 0x1e, 0x2e))))
        );

        buf.push_str("1;2c");
        assert_eq!(
            evaluate_osc_probe_buffer(&buf),
            (true, Some(((0xcd, 0xd6, 0xf4), (0x1e, 0x1e, 0x2e))))
        );

        // Non-OSC terminal replying only to DA1 finishes immediately with None.
        assert_eq!(evaluate_osc_probe_buffer("\x1b[?1;2c"), (true, None));
    }

    #[test]
    fn parses_colorfgbg_heuristic() {
        assert_eq!(parse_colorfgbg_is_light("0;15"), Some(true));
        assert_eq!(parse_colorfgbg_is_light("15;0"), Some(false));
        assert_eq!(parse_colorfgbg_is_light("invalid"), None);
    }

    #[test]
    fn probe_theme_returns_safely_in_tests() {
        let theme = probe_theme();
        assert_eq!(theme.bg, Color::Reset);
        assert_eq!(theme.fg, Color::Reset);
    }
}
