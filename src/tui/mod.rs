use std::error::Error;
use std::io::{self, Stdout};
use std::time::Duration;

use chrono::{DateTime, Utc};
use crossterm::cursor::Show;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState, Wrap};

use crate::engine::EngineHandle;
use crate::model::{
    EngineCommand, EngineEvent, EngineSnapshot, EventLevel, IpFamily, NodeRecord, NodeStatus,
};

const POLL_INTERVAL: Duration = Duration::from_millis(120);
const LATENCY_STEP_MS: f64 = 25.0;

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err);
        }

        let backend = CrosstermBackend::new(stdout);
        let terminal = match Terminal::new(backend) {
            Ok(term) => term,
            Err(err) => {
                let _ = execute!(io::stdout(), LeaveAlternateScreen);
                let _ = disable_raw_mode();
                return Err(err);
            }
        };

        let mut guard = Self { terminal };
        guard.terminal.hide_cursor()?;
        guard.terminal.clear()?;
        Ok(guard)
    }

    fn terminal_mut(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        &mut self.terminal
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen, Show);
        let _ = self.terminal.show_cursor();
    }
}

/// Runs the interactive terminal user interface until the user quits or a stop signal arrives.
pub fn run_tui(mut engine: EngineHandle) -> Result<(), Box<dyn Error>> {
    let mut guard = TerminalGuard::enter()?;
    let mut selected: usize = 0;

    loop {
        if engine.is_cancelled() {
            break;
        }
        let snapshot = engine.snapshot();
        if !snapshot.running {
            break;
        }

        selected = clamp_selected(selected, snapshot.nodes.len());
        guard
            .terminal_mut()
            .draw(|frame| render_ui(frame, &snapshot, selected))?;

        if !event::poll(POLL_INTERVAL)? {
            continue;
        }

        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
                continue;
            }

            match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Up | KeyCode::Char('k') => {
                    selected = selected.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if selected + 1 < snapshot.nodes.len() {
                        selected += 1;
                    }
                }
                KeyCode::Char(' ') => {
                    let _ = engine.send(EngineCommand::ToggleAutoBlock);
                }
                KeyCode::Char('u') => {
                    if let Some(node) = snapshot.nodes.get(selected)
                        && node.status == NodeStatus::Blocked
                    {
                        let _ = engine.send(EngineCommand::UnblockNode(node.ip));
                    }
                }
                KeyCode::Char('c') => {
                    let _ = engine.send(EngineCommand::ClearAll);
                }
                KeyCode::Char('6') => {
                    let _ = engine.send(EngineCommand::ToggleIpv6);
                }
                KeyCode::Char('s') => {
                    let _ = engine.send(EngineCommand::ToggleSubnetQuarantine);
                }
                KeyCode::Char('+' | '=') => {
                    let _ = engine.send(EngineCommand::AdjustMaxLatency(LATENCY_STEP_MS));
                }
                KeyCode::Char('-') => {
                    let _ = engine.send(EngineCommand::AdjustMaxLatency(-LATENCY_STEP_MS));
                }
                _ => {}
            }
        }
    }

    drop(guard);
    engine.shutdown();
    Ok(())
}

/// Renders the complete TUI layout from an immutable engine snapshot.
pub fn render_ui(frame: &mut Frame, snapshot: &EngineSnapshot, selected: usize) {
    render_ui_at(frame, snapshot, selected, Utc::now());
}

fn render_ui_at(frame: &mut Frame, snapshot: &EngineSnapshot, selected: usize, now: DateTime<Utc>) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Min(8),
            Constraint::Length(1),
        ])
        .split(frame.area());

    render_header(frame, outer[0], snapshot);

    let body = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(65), Constraint::Percentage(35)])
        .split(outer[1]);

    render_nodes(frame, body[0], snapshot, selected, now);
    render_events(frame, body[1], &snapshot.events);
    render_footer(frame, outer[2]);
}

fn render_header(frame: &mut Frame, area: Rect, snapshot: &EngineSnapshot) {
    let title = format!(" Douyin Route Optimizer v{} ", crate::version());

    let (badge_text, badge_style) = if snapshot.dry_run {
        (
            " DRY-RUN ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
    } else if snapshot.auto_block {
        (
            " ACTIVE ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (
            " PAUSED ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    };

    let (priv_text, priv_style) = if snapshot.platform.is_elevated {
        (
            "ADMIN",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (
            "OBSERVE ONLY (run elevated to block)",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    };

    let target_name = if snapshot.platform.target_process.is_empty() {
        snapshot.config.target_process.as_str()
    } else {
        snapshot.platform.target_process.as_str()
    };

    let (target_text, target_style) = if snapshot.douyin_pids.is_empty() {
        (
            format!("Waiting for {target_name}..."),
            Style::default().fg(Color::Yellow),
        )
    } else {
        (
            format!("Running: {} PIDs", snapshot.douyin_pids.len()),
            Style::default().fg(Color::Green),
        )
    };

    let line1 = Line::from(vec![
        Span::styled(badge_text, badge_style),
        Span::raw("  "),
        Span::styled(
            snapshot.platform.backend_name.as_str(),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  |  "),
        Span::styled(priv_text, priv_style),
    ]);

    let line2 = Line::from(vec![
        Span::styled("Douyin: ", Style::default().fg(Color::DarkGray)),
        Span::styled(target_text, target_style),
        Span::raw("  |  "),
        Span::styled("Blocks: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            snapshot.active_block_count.to_string(),
            Style::default()
                .fg(if snapshot.active_block_count > 0 {
                    Color::Red
                } else {
                    Color::White
                })
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let ipv6_on = snapshot.config.enable_ipv6;
    let subnet_on = snapshot.config.subnet_quarantine;
    let line3 = Line::from(vec![
        Span::styled("Limit: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("<= {:.0}ms", snapshot.config.max_latency_ms),
            Style::default().fg(Color::White),
        ),
        Span::raw("  |  "),
        Span::styled("IPv6: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            if ipv6_on { "ON" } else { "OFF" },
            Style::default().fg(if ipv6_on {
                Color::Green
            } else {
                Color::DarkGray
            }),
        ),
        Span::raw("  |  "),
        Span::styled("Subnet: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            if subnet_on { "ON" } else { "OFF" },
            Style::default().fg(if subnet_on {
                Color::Green
            } else {
                Color::DarkGray
            }),
        ),
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            title,
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(Color::DarkGray));

    let header = Paragraph::new(vec![line1, line2, line3]).block(block);
    frame.render_widget(header, area);
}

fn render_nodes(
    frame: &mut Frame,
    area: Rect,
    snapshot: &EngineSnapshot,
    selected: usize,
    now: DateTime<Utc>,
) {
    let title = format!(" Nodes ({}) ", snapshot.nodes.len());
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            title,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(Color::DarkGray));

    if snapshot.nodes.is_empty() {
        let hint = Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                "No Douyin CDN nodes observed yet.",
                Style::default().fg(Color::Gray),
            )),
            Line::from(Span::styled(
                "Play a video or open a live stream in Douyin to discover and probe CDN routes.",
                Style::default().fg(Color::DarkGray),
            )),
        ])
        .block(block)
        .wrap(Wrap { trim: true });
        frame.render_widget(hint, area);
        return;
    }

    let header = Row::new([
        "IP",
        "Ver",
        "Status",
        "Median",
        "Jitter",
        "OK",
        "Conns",
        "Cooldown / Reason",
    ])
    .style(
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    );

    let rows: Vec<Row> = snapshot
        .nodes
        .iter()
        .map(|node| {
            let ver = match node.family {
                IpFamily::V4 => "v4",
                IpFamily::V6 => "v6",
            };
            let status_style = status_style(node.status);
            let median = node
                .metrics
                .and_then(|m| m.median_ms)
                .map(|ms| format!("{ms:.1}ms"))
                .unwrap_or_else(|| "-".to_string());
            let jitter = node
                .metrics
                .and_then(|m| m.jitter_ms)
                .map(|ms| format!("{ms:.1}ms"))
                .unwrap_or_else(|| "-".to_string());
            let ok = node
                .metrics
                .map(|m| format!("{}/{}", m.success, m.total))
                .unwrap_or_else(|| "-".to_string());
            let conns = node.active_connections.to_string();
            let detail = format_cooldown_reason(node, now);

            Row::new([
                Cell::from(node.ip.to_string()),
                Cell::from(ver),
                Cell::from(node.status.to_string()).style(status_style),
                Cell::from(median),
                Cell::from(jitter),
                Cell::from(ok),
                Cell::from(conns),
                Cell::from(detail),
            ])
        })
        .collect();

    let widths = [
        Constraint::Fill(2),
        Constraint::Length(3),
        Constraint::Length(7),
        Constraint::Length(8),
        Constraint::Length(7),
        Constraint::Length(5),
        Constraint::Length(5),
        Constraint::Fill(2),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .highlight_symbol("> ")
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));

    let clamped = clamp_selected(selected, snapshot.nodes.len());
    let mut state = TableState::default().with_selected(Some(clamped));
    frame.render_stateful_widget(table, area, &mut state);
}

fn render_events(frame: &mut Frame, area: Rect, events: &[EngineEvent]) {
    let title = format!(" Events ({}) ", events.len());
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            title,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(Color::DarkGray));

    let visible_rows = area.height.saturating_sub(2) as usize;
    if events.is_empty() || visible_rows == 0 {
        let placeholder = Paragraph::new(Line::from(Span::styled(
            "Waiting for engine events...",
            Style::default().fg(Color::DarkGray),
        )))
        .block(block);
        frame.render_widget(placeholder, area);
        return;
    }

    let start = events.len().saturating_sub(visible_rows);
    let lines: Vec<Line> = events[start..]
        .iter()
        .map(|ev| {
            let ts = ev.timestamp.format("%H:%M:%S").to_string();
            let (tag, tag_style, msg_style) = event_styles(ev.level);
            Line::from(vec![
                Span::styled(ts, Style::default().fg(Color::DarkGray)),
                Span::raw(" "),
                Span::styled(tag, tag_style),
                Span::raw(" "),
                Span::styled(ev.message.as_str(), msg_style),
            ])
        })
        .collect();

    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
}

fn render_footer(frame: &mut Frame, area: Rect) {
    let text = if area.width >= 84 {
        "q Quit | Space Auto-block | u Unblock | c Clear | 6 IPv6 | s Subnet | +/- Threshold"
    } else {
        "q Quit | Space Auto | u Unblock | c Clear | 6 IPv6 | s Subnet | +/- Limit"
    };

    let footer = Paragraph::new(Line::from(Span::styled(
        text,
        Style::default().fg(Color::Gray),
    )));
    frame.render_widget(footer, area);
}

fn clamp_selected(selected: usize, len: usize) -> usize {
    if len == 0 { 0 } else { selected.min(len - 1) }
}

fn status_style(status: NodeStatus) -> Style {
    match status {
        NodeStatus::Good => Style::default().fg(Color::Green),
        NodeStatus::Normal => Style::default().fg(Color::Cyan),
        NodeStatus::Blocked => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        NodeStatus::Expired => Style::default().fg(Color::DarkGray),
    }
}

fn event_styles(level: EventLevel) -> (&'static str, Style, Style) {
    match level {
        EventLevel::Info => (
            "[INFO]",
            Style::default().fg(Color::Cyan),
            Style::default().fg(Color::White),
        ),
        EventLevel::Warn => (
            "[WARN]",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            Style::default().fg(Color::Yellow),
        ),
        EventLevel::Error => (
            "[ERR ]",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            Style::default().fg(Color::Red),
        ),
        EventLevel::Action => (
            "[ACT ]",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
            Style::default().fg(Color::Green),
        ),
    }
}

fn format_cooldown_reason(node: &NodeRecord, now: DateTime<Utc>) -> String {
    if node.status == NodeStatus::Blocked {
        let remaining = node
            .blocked_until
            .and_then(|until| (until - now).to_std().ok())
            .map(format_remaining);

        match (remaining, node.block_reason.as_deref()) {
            (Some(rem), Some(reason)) => format!("{rem} {reason}"),
            (Some(rem), None) => rem,
            (None, Some(reason)) => reason.to_string(),
            (None, None) => "expiring".to_string(),
        }
    } else {
        node.block_reason.clone().unwrap_or_else(|| "-".to_string())
    }
}

fn format_remaining(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    if mins > 0 {
        format!("{mins}m{secs:02}s")
    } else {
        format!("{secs}s")
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::config::AppConfig;
    use crate::model::{PlatformInfo, ProbeMetrics};

    fn render_to_string(
        width: u16,
        height: u16,
        snapshot: &EngineSnapshot,
        selected: usize,
        now: DateTime<Utc>,
    ) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| render_ui_at(frame, snapshot, selected, now))
            .expect("render frame");

        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn base_snapshot(elevated: bool) -> EngineSnapshot {
        EngineSnapshot {
            running: true,
            auto_block: true,
            dry_run: false,
            platform: PlatformInfo {
                os: "windows".to_string(),
                backend_name: "windows-wfp".to_string(),
                is_elevated: elevated,
                per_app_blocking: true,
                supports_ipv6: true,
                target_process: "douyin".to_string(),
            },
            config: AppConfig::default(),
            douyin_pids: Vec::new(),
            douyin_path: None,
            nodes: Vec::new(),
            subnets: Vec::new(),
            active_block_count: 0,
            events: Vec::new(),
        }
    }

    fn populated_snapshot(now: DateTime<Utc>) -> EngineSnapshot {
        let mut snapshot = base_snapshot(true);
        snapshot.douyin_pids = vec![1024, 2048];
        snapshot.active_block_count = 1;
        snapshot.nodes = vec![
            NodeRecord {
                ip: "110.242.68.66".parse().unwrap(),
                family: IpFamily::V4,
                subnet: "110.242.68.0/24".to_string(),
                port: 443,
                status: NodeStatus::Good,
                metrics: Some(ProbeMetrics {
                    success: 5,
                    total: 5,
                    median_ms: Some(32.5),
                    avg_ms: Some(34.0),
                    jitter_ms: Some(4.2),
                }),
                consecutive_bad: 0,
                active_connections: 3,
                first_seen: now - TimeDelta::minutes(5),
                last_seen: now,
                last_probed: Some(now),
                blocked_at: None,
                blocked_until: None,
                block_reason: None,
            },
            NodeRecord {
                ip: "2408:8000:1234::1".parse().unwrap(),
                family: IpFamily::V6,
                subnet: "2408:8000:1234::/48".to_string(),
                port: 443,
                status: NodeStatus::Blocked,
                metrics: Some(ProbeMetrics {
                    success: 2,
                    total: 5,
                    median_ms: Some(342.0),
                    avg_ms: Some(360.0),
                    jitter_ms: Some(128.5),
                }),
                consecutive_bad: 2,
                active_connections: 0,
                first_seen: now - TimeDelta::minutes(10),
                last_seen: now - TimeDelta::minutes(1),
                last_probed: Some(now - TimeDelta::minutes(1)),
                blocked_at: Some(now - TimeDelta::minutes(1)),
                blocked_until: Some(now + TimeDelta::seconds(14 * 60 + 35)),
                block_reason: Some("high latency".to_string()),
            },
            NodeRecord {
                ip: "1.1.1.1".parse().unwrap(),
                family: IpFamily::V4,
                subnet: "1.1.1.0/24".to_string(),
                port: 443,
                status: NodeStatus::Normal,
                metrics: None,
                consecutive_bad: 0,
                active_connections: 1,
                first_seen: now,
                last_seen: now,
                last_probed: None,
                blocked_at: None,
                blocked_until: None,
                block_reason: None,
            },
            NodeRecord {
                ip: "8.8.8.8".parse().unwrap(),
                family: IpFamily::V4,
                subnet: "8.8.8.0/24".to_string(),
                port: 443,
                status: NodeStatus::Expired,
                metrics: None,
                consecutive_bad: 0,
                active_connections: 0,
                first_seen: now - TimeDelta::hours(1),
                last_seen: now - TimeDelta::minutes(40),
                last_probed: None,
                blocked_at: None,
                blocked_until: None,
                block_reason: None,
            },
        ];
        snapshot.events = vec![
            EngineEvent {
                timestamp: now - TimeDelta::seconds(30),
                level: EventLevel::Info,
                message: "Discovered 110.242.68.66".to_string(),
            },
            EngineEvent {
                timestamp: now - TimeDelta::seconds(20),
                level: EventLevel::Action,
                message: "Blocked 2408:8000:1234::1 (high latency)".to_string(),
            },
            EngineEvent {
                timestamp: now - TimeDelta::seconds(10),
                level: EventLevel::Warn,
                message: "Probe timeout on 2408:8000:1234::1".to_string(),
            },
            EngineEvent {
                timestamp: now,
                level: EventLevel::Error,
                message: "Sample error log".to_string(),
            },
        ];
        snapshot
    }

    #[test]
    fn renders_empty_snapshot_at_120x35_and_80x24() {
        let snapshot = base_snapshot(true);

        for (width, height) in [(120, 35), (80, 24)] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).expect("test terminal");
            terminal
                .draw(|frame| render_ui(frame, &snapshot, 0))
                .expect("render frame");

            let buffer = terminal.backend().buffer();
            let mut output = String::new();
            for y in 0..buffer.area.height {
                for x in 0..buffer.area.width {
                    output.push_str(buffer[(x, y)].symbol());
                }
                output.push('\n');
            }

            assert!(output.contains("Douyin Route Optimizer v"));
            assert!(output.contains("ACTIVE"));
            assert!(output.contains("windows-wfp"));
            assert!(output.contains("ADMIN"));
            assert!(output.contains("Waiting for douyin..."));
            assert!(output.contains("<= 150ms"));
            assert!(output.contains("No Douyin CDN nodes observed yet."));
            assert!(output.contains("q Quit"));
        }
    }

    #[test]
    fn renders_populated_ipv4_and_ipv6_nodes_at_120x35_and_80x24() {
        let now = Utc::now();
        let snapshot = populated_snapshot(now);

        let wide = render_to_string(120, 35, &snapshot, 1, now);
        assert!(wide.contains("Running: 2 PIDs"));
        assert!(wide.contains("110.242.68.66"));
        assert!(wide.contains("2408:8000:1234::1"));
        assert!(wide.contains("v4"));
        assert!(wide.contains("v6"));
        assert!(wide.contains("Good"));
        assert!(wide.contains("Blocked"));
        assert!(wide.contains("32.5ms"));
        assert!(wide.contains("5/5"));
        assert!(wide.contains("14m35s"));
        assert!(wide.contains("high latency"));
        assert!(wide.contains("[INFO]"));
        assert!(wide.contains("[ACT ]"));
        assert!(wide.contains("[WARN]"));
        assert!(wide.contains("[ERR ]"));
        assert!(wide.contains("Space Auto-block"));

        let compact = render_to_string(80, 24, &snapshot, 1, now);
        assert!(compact.contains("Running: 2 PIDs"));
        assert!(compact.contains("110.242.68.66"));
        assert!(compact.contains("2408:8000:1234::1"));
        assert!(compact.contains("14m35s"));
        assert!(compact.contains("Blocked"));
    }

    #[test]
    fn renders_unprivileged_observe_only_warning_and_badges() {
        let now = Utc::now();

        let mut observe = base_snapshot(false);
        observe.platform.backend_name = "macos-pf".to_string();
        observe.auto_block = false;
        for (width, height) in [(120, 35), (80, 24)] {
            let out = render_to_string(width, height, &observe, 0, now);
            assert!(out.contains("PAUSED"));
            assert!(out.contains("macos-pf"));
            assert!(out.contains("OBSERVE ONLY (run elevated to block)"));
        }

        let mut dry_run = base_snapshot(false);
        dry_run.dry_run = true;
        let out = render_to_string(80, 24, &dry_run, 0, now);
        assert!(out.contains("DRY-RUN"));
        assert!(out.contains("OBSERVE ONLY (run elevated to block)"));
    }

    #[test]
    fn clamps_selection_and_formats_remaining_cooldown() {
        assert_eq!(clamp_selected(5, 0), 0);
        assert_eq!(clamp_selected(5, 3), 2);
        assert_eq!(clamp_selected(1, 3), 1);

        assert_eq!(format_remaining(Duration::from_secs(45)), "45s");
        assert_eq!(format_remaining(Duration::from_secs(125)), "2m05s");
    }
}
