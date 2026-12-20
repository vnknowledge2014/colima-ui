//! Interactive Ratatui Terminal UI (`cui tui`) powered by GraphProtocol (`Podbag P2`).
//!
//! Features 6 live tabs (`1:Overview`, `2:Containers`, `3:Images`, `4:K8s`,
//! `5:Sandboxes`, `6:GAP`), Vim-friendly navigation (`j`/`k`/`g`/`G`), live `/`
//! filtering, `?` help overlay, safe `y`/`n` confirmation modal for mutating actions
//! (`s` start, `x` stop, `R` restart), RAII terminal cleanup, and deterministic `--once`
//! snapshot rendering via `TestBackend`.

use std::io::{self, Stdout};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Tabs, Wrap};
use ratatui::{Frame, Terminal};
use serde_json::{Value, json};

use super::args::TuiArgs;
use super::client::{DesktopClient, gap_call};
use super::output::{print_json_ok, truncate};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TuiTab {
    #[default]
    Overview,
    Containers,
    Images,
    K8s,
    Sandboxes,
    Gap,
}

impl TuiTab {
    pub const ALL: [TuiTab; 6] = [
        TuiTab::Overview,
        TuiTab::Containers,
        TuiTab::Images,
        TuiTab::K8s,
        TuiTab::Sandboxes,
        TuiTab::Gap,
    ];

    pub fn from_arg(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "containers" | "container" | "c" => Self::Containers,
            "images" | "image" | "buildx" | "i" => Self::Images,
            "k8s" | "kubernetes" | "pods" | "k" => Self::K8s,
            "sandboxes" | "sandbox" | "sb" => Self::Sandboxes,
            "gap" | "graphprotocol" | "g" => Self::Gap,
            _ => Self::Overview,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Overview => 0,
            Self::Containers => 1,
            Self::Images => 2,
            Self::K8s => 3,
            Self::Sandboxes => 4,
            Self::Gap => 5,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Overview => "1:Overview",
            Self::Containers => "2:Containers",
            Self::Images => "3:Images",
            Self::K8s => "4:K8s",
            Self::Sandboxes => "5:Sandboxes",
            Self::Gap => "6:GAP",
        }
    }

    pub const fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    pub const fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Default)]
pub struct TuiSnapshot {
    pub instances: Vec<Value>,
    pub containers: Vec<Value>,
    pub images: Vec<Value>,
    pub builders: Vec<Value>,
    pub pods: Vec<Value>,
    pub sandboxes: Vec<Value>,
    pub gap_status: Option<Value>,
    pub errors: Vec<String>,
    pub fetched_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingOp {
    pub prompt: String,
    pub op_name: String,
    pub args: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiEffect {
    None,
    Refresh,
    Quit,
    InvokeOp { op_name: String, args: Value },
}

#[derive(Debug, Clone, Default)]
pub struct TuiState {
    pub tab: TuiTab,
    pub selected: usize,
    pub filter: String,
    pub filter_mode: bool,
    pub show_help: bool,
    pub pending_confirm: Option<PendingOp>,
    pub status_line: String,
    pub snapshot: TuiSnapshot,
}

impl TuiState {
    pub fn new(initial_tab: TuiTab, snapshot: TuiSnapshot) -> Self {
        let mut st = Self {
            tab: initial_tab,
            snapshot,
            status_line: "Ready — press ? for keybindings, / to filter, q to quit.".to_owned(),
            ..Default::default()
        };
        st.clamp_selection();
        st
    }

    pub fn filtered_row_count(&self) -> usize {
        match self.tab {
            TuiTab::Overview => self.filtered_instances().len(),
            TuiTab::Containers => self.filtered_containers().len(),
            TuiTab::Images => self.filtered_images().len(),
            TuiTab::K8s => self.filtered_pods().len(),
            TuiTab::Sandboxes => self.filtered_sandboxes().len(),
            TuiTab::Gap => 8,
        }
    }

    pub fn clamp_selection(&mut self) {
        let len = self.filtered_row_count();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    fn matches_filter(&self, haystack: &str) -> bool {
        let needle = self.filter.trim();
        if needle.is_empty() {
            return true;
        }
        haystack
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    }

    pub fn filtered_instances(&self) -> Vec<&Value> {
        self.snapshot
            .instances
            .iter()
            .filter(|v| {
                let name = str_field(v, &["name", "Name"]);
                let status = str_field(v, &["status", "Status"]);
                let runtime = str_field(v, &["runtime", "Runtime"]);
                self.matches_filter(name)
                    || self.matches_filter(status)
                    || self.matches_filter(runtime)
            })
            .collect()
    }

    pub fn filtered_containers(&self) -> Vec<&Value> {
        self.snapshot
            .containers
            .iter()
            .filter(|v| {
                let names = container_name(v);
                let image = str_field(v, &["Image", "image"]);
                let state = str_field(v, &["State", "state"]);
                self.matches_filter(&names)
                    || self.matches_filter(image)
                    || self.matches_filter(state)
            })
            .collect()
    }

    pub fn filtered_images(&self) -> Vec<&Value> {
        self.snapshot
            .images
            .iter()
            .filter(|v| {
                let repo = str_field(v, &["Repository", "repository"]);
                let tag = str_field(v, &["Tag", "tag"]);
                self.matches_filter(repo) || self.matches_filter(tag)
            })
            .collect()
    }

    pub fn filtered_pods(&self) -> Vec<&Value> {
        self.snapshot
            .pods
            .iter()
            .filter(|v| {
                let name = str_field(v, &["name", "Name"]);
                let ns = str_field(v, &["namespace", "Namespace"]);
                let st = str_field(v, &["status", "Status"]);
                self.matches_filter(name)
                    || self.matches_filter(ns)
                    || self.matches_filter(st)
            })
            .collect()
    }

    pub fn filtered_sandboxes(&self) -> Vec<&Value> {
        self.snapshot
            .sandboxes
            .iter()
            .filter(|v| {
                let name = str_field(v, &["name"]);
                let image = str_field(v, &["image"]);
                let st = str_field(v, &["status"]);
                self.matches_filter(name)
                    || self.matches_filter(image)
                    || self.matches_filter(st)
            })
            .collect()
    }

    fn selected_action(&self, verb: &str) -> Option<(PendingOp, bool)> {
        match self.tab {
            TuiTab::Overview => {
                let item = *self.filtered_instances().get(self.selected)?;
                let name = str_field(item, &["name", "Name"]).to_owned();
                if name.is_empty() {
                    return None;
                }
                match verb {
                    "start" => Some((
                        PendingOp {
                            prompt: format!("Start Colima VM '{name}'?"),
                            op_name: "startInstance".to_owned(),
                            args: json!({ "config": { "profile": name } }),
                        },
                        false,
                    )),
                    "stop" => Some((
                        PendingOp {
                            prompt: format!("Stop Colima VM '{name}'? [y/N]"),
                            op_name: "stopInstance".to_owned(),
                            args: json!({ "profile": name }),
                        },
                        true,
                    )),
                    _ => None,
                }
            }
            TuiTab::Containers => {
                let item = *self.filtered_containers().get(self.selected)?;
                let cid = str_field(item, &["Id", "id"]).to_owned();
                let cname = container_name(item);
                let target = if cid.is_empty() { cname.clone() } else { cid };
                if target.is_empty() {
                    return None;
                }
                match verb {
                    "start" => Some((
                        PendingOp {
                            prompt: format!("Start container '{cname}'"),
                            op_name: "startContainer".to_owned(),
                            args: json!({ "containerId": target }),
                        },
                        false,
                    )),
                    "stop" => Some((
                        PendingOp {
                            prompt: format!("Stop container '{cname}'? [y/N]"),
                            op_name: "stopContainer".to_owned(),
                            args: json!({ "containerId": target }),
                        },
                        true,
                    )),
                    "restart" => Some((
                        PendingOp {
                            prompt: format!("Restart container '{cname}'? [y/N]"),
                            op_name: "restartContainer".to_owned(),
                            args: json!({ "containerId": target }),
                        },
                        true,
                    )),
                    _ => None,
                }
            }
            TuiTab::Sandboxes => {
                let item = *self.filtered_sandboxes().get(self.selected)?;
                let name = str_field(item, &["name"]).to_owned();
                let cid = str_field(item, &["containerId", "containerName"]).to_owned();
                if cid.is_empty() {
                    return None;
                }
                match verb {
                    "start" => Some((
                        PendingOp {
                            prompt: format!("Start sandbox container '{name}'"),
                            op_name: "startContainer".to_owned(),
                            args: json!({ "containerId": cid }),
                        },
                        false,
                    )),
                    "stop" => Some((
                        PendingOp {
                            prompt: format!("Stop sandbox container '{name}'? [y/N]"),
                            op_name: "stopContainer".to_owned(),
                            args: json!({ "containerId": cid }),
                        },
                        true,
                    )),
                    "restart" => Some((
                        PendingOp {
                            prompt: format!("Restart sandbox container '{name}'? [y/N]"),
                            op_name: "restartContainer".to_owned(),
                            args: json!({ "containerId": cid }),
                        },
                        true,
                    )),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Pure key-event state machine so every keybinding and modal path can be unit tested cleanly.
pub fn handle_key_event(state: &mut TuiState, key: KeyEvent) -> TuiEffect {
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c')) {
        return TuiEffect::Quit;
    }

    if let Some(pending) = state.pending_confirm.clone() {
        match key.code {
            KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                state.pending_confirm = None;
                state.status_line = format!("Running {}...", pending.op_name);
                return TuiEffect::InvokeOp {
                    op_name: pending.op_name,
                    args: pending.args,
                };
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                state.pending_confirm = None;
                state.status_line = "Cancelled.".to_owned();
                return TuiEffect::None;
            }
            _ => return TuiEffect::None,
        }
    }

    if state.filter_mode {
        match key.code {
            KeyCode::Esc => {
                state.filter_mode = false;
                state.filter.clear();
                state.clamp_selection();
                state.status_line = "Cleared filter.".to_owned();
            }
            KeyCode::Enter => {
                state.filter_mode = false;
                state.clamp_selection();
                state.status_line = format!("Filter active: '{}'", state.filter);
            }
            KeyCode::Backspace => {
                state.filter.pop();
                state.clamp_selection();
            }
            KeyCode::Char(c) => {
                state.filter.push(c);
                state.clamp_selection();
            }
            _ => {}
        }
        return TuiEffect::None;
    }

    if state.show_help {
        if matches!(key.code, KeyCode::Esc | KeyCode::Char('?' | 'q')) {
            state.show_help = false;
        }
        return TuiEffect::None;
    }

    match key.code {
        KeyCode::Char('q') => TuiEffect::Quit,
        KeyCode::Char('?') => {
            state.show_help = true;
            TuiEffect::None
        }
        KeyCode::Char('/') => {
            state.filter_mode = true;
            state.status_line = "Filter mode: type text, Enter to apply, Esc to clear.".to_owned();
            TuiEffect::None
        }
        KeyCode::Char('r') => {
            state.status_line = "Refreshing snapshot via GraphProtocol...".to_owned();
            TuiEffect::Refresh
        }
        KeyCode::Tab | KeyCode::Right => {
            state.tab = state.tab.next();
            state.selected = 0;
            state.clamp_selection();
            TuiEffect::None
        }
        KeyCode::BackTab | KeyCode::Left => {
            state.tab = state.tab.prev();
            state.selected = 0;
            state.clamp_selection();
            TuiEffect::None
        }
        KeyCode::Char('1') => switch_tab(state, TuiTab::Overview),
        KeyCode::Char('2') => switch_tab(state, TuiTab::Containers),
        KeyCode::Char('3') => switch_tab(state, TuiTab::Images),
        KeyCode::Char('4') => switch_tab(state, TuiTab::K8s),
        KeyCode::Char('5') => switch_tab(state, TuiTab::Sandboxes),
        KeyCode::Char('6') => switch_tab(state, TuiTab::Gap),
        KeyCode::Down | KeyCode::Char('j') => {
            let max = state.filtered_row_count().saturating_sub(1);
            if state.selected < max {
                state.selected += 1;
            }
            TuiEffect::None
        }
        KeyCode::Up | KeyCode::Char('k') => {
            state.selected = state.selected.saturating_sub(1);
            TuiEffect::None
        }
        KeyCode::Char('g') => {
            state.selected = 0;
            TuiEffect::None
        }
        KeyCode::Char('G') => {
            state.selected = state.filtered_row_count().saturating_sub(1);
            TuiEffect::None
        }
        KeyCode::Char('s') => trigger_row_action(state, "start"),
        KeyCode::Char('x') => trigger_row_action(state, "stop"),
        KeyCode::Char('R') => trigger_row_action(state, "restart"),
        _ => TuiEffect::None,
    }
}

fn switch_tab(state: &mut TuiState, tab: TuiTab) -> TuiEffect {
    state.tab = tab;
    state.selected = 0;
    state.clamp_selection();
    TuiEffect::None
}

fn trigger_row_action(state: &mut TuiState, verb: &str) -> TuiEffect {
    let Some((pending, needs_confirm)) = state.selected_action(verb) else {
        state.status_line = format!("No '{verb}' action available on current selection.");
        return TuiEffect::None;
    };
    if needs_confirm {
        state.pending_confirm = Some(pending);
        TuiEffect::None
    } else {
        state.status_line = format!("Running {}...", pending.op_name);
        TuiEffect::InvokeOp {
            op_name: pending.op_name,
            args: pending.args,
        }
    }
}

fn str_field<'a>(val: &'a Value, keys: &[&str]) -> &'a str {
    for k in keys {
        if let Some(s) = val.get(*k).and_then(Value::as_str) {
            return s;
        }
    }
    ""
}

fn u64_field(val: &Value, key: &str) -> Option<u64> {
    val.get(key)
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)))
}

fn container_name(val: &Value) -> String {
    if let Some(s) = val.get("Names").and_then(Value::as_str) {
        return s.trim_start_matches('/').to_owned();
    }
    if let Some(arr) = val.get("Names").and_then(Value::as_array) {
        if let Some(first) = arr.first().and_then(Value::as_str) {
            return first.trim_start_matches('/').to_owned();
        }
    }
    str_field(val, &["Name", "name", "Id"]).to_owned()
}

pub async fn fetch_snapshot(client: Option<&DesktopClient>) -> TuiSnapshot {
    let timeout = Duration::from_secs(3);
    let (res_inst, res_cnt, res_img, res_bx, res_pods, res_sb, res_gap) = tokio::join!(
        gap_call(client, "query", "instances", json!({}), timeout),
        gap_call(client, "query", "containers", json!({ "all": true }), timeout),
        gap_call(client, "query", "images", json!({}), timeout),
        gap_call(client, "query", "buildxList", json!({}), timeout),
        gap_call(client, "query", "k8sPods", json!({ "namespace": "all" }), timeout),
        gap_call(client, "query", "sandboxList", json!({}), timeout),
        gap_call(client, "query", "gapStatus", json!({}), timeout),
    );

    let mut snap = TuiSnapshot {
        fetched_at: chrono::Utc::now().format("%H:%M:%S UTC").to_string(),
        ..Default::default()
    };

    if let Ok(v) = res_inst {
        snap.instances = v.as_array().cloned().unwrap_or_default();
    } else if let Err(e) = res_inst {
        snap.errors.push(format!("instances: {e}"));
    }
    if let Ok(v) = res_cnt {
        snap.containers = v.as_array().cloned().unwrap_or_default();
    } else if let Err(e) = res_cnt {
        snap.errors.push(format!("containers: {e}"));
    }
    if let Ok(v) = res_img {
        snap.images = v.as_array().cloned().unwrap_or_default();
    } else if let Err(e) = res_img {
        snap.errors.push(format!("images: {e}"));
    }
    if let Ok(v) = res_bx {
        snap.builders = v.as_array().cloned().unwrap_or_default();
    } else if let Err(e) = res_bx {
        snap.errors.push(format!("buildx: {e}"));
    }
    if let Ok(v) = res_pods {
        snap.pods = v.as_array().cloned().unwrap_or_default();
    } else if let Err(e) = res_pods {
        snap.errors.push(format!("k8s: {e}"));
    }
    if let Ok(v) = res_sb {
        snap.sandboxes = v.as_array().cloned().unwrap_or_default();
    } else if let Err(e) = res_sb {
        snap.errors.push(format!("sandboxes: {e}"));
    }
    if let Ok(v) = res_gap {
        snap.gap_status = Some(v);
    } else if let Err(e) = res_gap {
        snap.errors.push(format!("gap: {e}"));
    }

    snap
}

pub fn render_tui(frame: &mut Frame, state: &TuiState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(2),
        ])
        .split(frame.area());

    let titles: Vec<Line> = TuiTab::ALL.iter().map(|t| Line::from(t.title())).collect();
    let header_title = format!(
        " ColimaUI TUI (GAP v1.5.0) — Updated {} ",
        if state.snapshot.fetched_at.is_empty() {
            "init"
        } else {
            &state.snapshot.fetched_at
        }
    );
    let tabs = Tabs::new(titles)
        .select(state.tab.index())
        .block(Block::default().borders(Borders::ALL).title(header_title))
        .highlight_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_widget(tabs, chunks[0]);

    render_tab_body(frame, state, chunks[1]);

    let filter_badge = if state.filter_mode {
        format!(" | FILTER: {}_", state.filter)
    } else if !state.filter.is_empty() {
        format!(" | Filter: '{}'", state.filter)
    } else {
        String::new()
    };
    let footer = Paragraph::new(format!(
        "{}{filter_badge}  |  [1-6/Tab] Switch  [j/k] Select  [/] Filter  [s/x/R] Control  [?] Help  [q] Quit",
        state.status_line
    ))
    .style(Style::default().fg(Color::DarkGray))
    .block(Block::default().borders(Borders::TOP));
    frame.render_widget(footer, chunks[2]);

    if state.show_help {
        render_centered_modal(
            frame,
            64,
            13,
            " ColimaUI TUI Keybindings ",
            &[
                "1..6 / Tab / Shift+Tab / Left / Right : Switch view tab",
                "j / k / Up / Down / g / G             : Move row selection",
                "/                                     : Live substring filter",
                "s                                     : Start selected VM / container",
                "x / R                                 : Stop / Restart (with y/n confirm)",
                "r                                     : Refresh live snapshot via GAP",
                "? / Esc / q / Ctrl+C                  : Toggle help / Exit TUI",
            ],
        );
    } else if let Some(ref pending) = state.pending_confirm {
        render_centered_modal(
            frame,
            60,
            7,
            " Confirm Mutating Operation ",
            &[
                &pending.prompt,
                "",
                "Press [y] or [Enter] to confirm, [n] or [Esc] to cancel.",
            ],
        );
    }
}

fn render_tab_body(frame: &mut Frame, state: &TuiState, area: Rect) {
    match state.tab {
        TuiTab::Overview => {
            let split = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(4), Constraint::Min(4)])
                .split(area);

            let gap_ops = state
                .snapshot
                .gap_status
                .as_ref()
                .and_then(|g| u64_field(g, "operationCount"))
                .unwrap_or(0);
            let kpis = Paragraph::new(format!(
                "VMs: {}  |  Containers: {}  |  Images: {} (Buildx: {})  |  K8s Pods: {}  |  Sandboxes: {}  |  GAP Ops: {}",
                state.snapshot.instances.len(),
                state.snapshot.containers.len(),
                state.snapshot.images.len(),
                state.snapshot.builders.len(),
                state.snapshot.pods.len(),
                state.snapshot.sandboxes.len(),
                gap_ops,
            ))
            .wrap(Wrap { trim: true })
            .block(Block::default().borders(Borders::ALL).title(" Summary "));
            frame.render_widget(kpis, split[0]);

            let filtered = state.filtered_instances();
            let rows: Vec<Row> = filtered
                .iter()
                .map(|inst| {
                    let name = str_field(inst, &["name", "Name"]);
                    let status = str_field(inst, &["status", "Status"]);
                    let arch = str_field(inst, &["arch", "Arch"]);
                    let runtime = str_field(inst, &["runtime", "Runtime"]);
                    let cpus = u64_field(inst, "cpus").unwrap_or(0);
                    Row::new(vec![
                        Cell::from(name.to_owned()),
                        Cell::from(status.to_owned()),
                        Cell::from(runtime.to_owned()),
                        Cell::from(arch.to_owned()),
                        Cell::from(format!("{cpus} CPU")),
                    ])
                })
                .collect();
            render_table(
                frame,
                split[1],
                " Colima Instances ",
                &["PROFILE", "STATUS", "RUNTIME", "ARCH", "CPU"],
                rows,
                &[
                    Constraint::Percentage(24),
                    Constraint::Percentage(18),
                    Constraint::Percentage(18),
                    Constraint::Percentage(18),
                    Constraint::Percentage(22),
                ],
                state.selected,
                "No Colima instances found (start Colima or press r to refresh).",
            );
        }
        TuiTab::Containers => {
            let filtered = state.filtered_containers();
            let rows: Vec<Row> = filtered
                .iter()
                .map(|c| {
                    Row::new(vec![
                        Cell::from(truncate(&container_name(c), 28)),
                        Cell::from(truncate(str_field(c, &["Image", "image"]), 28)),
                        Cell::from(str_field(c, &["State", "state"]).to_owned()),
                        Cell::from(truncate(str_field(c, &["Status", "status"]), 24)),
                    ])
                })
                .collect();
            render_table(
                frame,
                area,
                " Docker Containers ",
                &["NAME", "IMAGE", "STATE", "STATUS"],
                rows,
                &[
                    Constraint::Percentage(26),
                    Constraint::Percentage(30),
                    Constraint::Percentage(14),
                    Constraint::Percentage(30),
                ],
                state.selected,
                "No containers matching filter.",
            );
        }
        TuiTab::Images => {
            let filtered = state.filtered_images();
            let title = format!(" OCI Images (Buildx Builders: {}) ", state.snapshot.builders.len());
            let rows: Vec<Row> = filtered
                .iter()
                .map(|img| {
                    Row::new(vec![
                        Cell::from(truncate(str_field(img, &["Repository", "repository"]), 34)),
                        Cell::from(truncate(str_field(img, &["Tag", "tag"]), 16)),
                        Cell::from(truncate(str_field(img, &["Id", "id"]), 16)),
                        Cell::from(str_field(img, &["Size", "size"]).to_owned()),
                    ])
                })
                .collect();
            render_table(
                frame,
                area,
                &title,
                &["REPOSITORY", "TAG", "ID", "SIZE"],
                rows,
                &[
                    Constraint::Percentage(42),
                    Constraint::Percentage(20),
                    Constraint::Percentage(22),
                    Constraint::Percentage(16),
                ],
                state.selected,
                "No OCI images found.",
            );
        }
        TuiTab::K8s => {
            let filtered = state.filtered_pods();
            let rows: Vec<Row> = filtered
                .iter()
                .map(|pod| {
                    Row::new(vec![
                        Cell::from(truncate(str_field(pod, &["name", "Name"]), 30)),
                        Cell::from(str_field(pod, &["namespace", "Namespace"]).to_owned()),
                        Cell::from(str_field(pod, &["status", "Status"]).to_owned()),
                        Cell::from(str_field(pod, &["ready", "Ready"]).to_owned()),
                    ])
                })
                .collect();
            render_table(
                frame,
                area,
                " Kubernetes Pods ",
                &["POD", "NAMESPACE", "STATUS", "READY"],
                rows,
                &[
                    Constraint::Percentage(36),
                    Constraint::Percentage(24),
                    Constraint::Percentage(22),
                    Constraint::Percentage(18),
                ],
                state.selected,
                "No Kubernetes pods reachable.",
            );
        }
        TuiTab::Sandboxes => {
            let filtered = state.filtered_sandboxes();
            let rows: Vec<Row> = filtered
                .iter()
                .map(|sb| {
                    Row::new(vec![
                        Cell::from(truncate(str_field(sb, &["name"]), 24)),
                        Cell::from(str_field(sb, &["status"]).to_owned()),
                        Cell::from(truncate(str_field(sb, &["image"]), 24)),
                        Cell::from(truncate(str_field(sb, &["repoPath"]), 32)),
                    ])
                })
                .collect();
            render_table(
                frame,
                area,
                " Git-Backed Agent Sandboxes ",
                &["NAME", "STATUS", "IMAGE", "REPO"],
                rows,
                &[
                    Constraint::Percentage(22),
                    Constraint::Percentage(20),
                    Constraint::Percentage(24),
                    Constraint::Percentage(34),
                ],
                state.selected,
                "No AI sandboxes created.",
            );
        }
        TuiTab::Gap => {
            let g = state.snapshot.gap_status.as_ref();
            let str_or = |key: &str| -> String {
                g.and_then(|v| v.get(key))
                    .and_then(Value::as_str)
                    .unwrap_or("—")
                    .to_owned()
            };
            let u64_or = |key: &str| -> String {
                g.and_then(|v| u64_field(v, key))
                    .map_or_else(|| "—".to_owned(), |n| n.to_string())
            };
            let bool_or = |key: &str| -> String {
                g.and_then(|v| v.get(key))
                    .and_then(Value::as_bool)
                    .map_or_else(|| "false".to_owned(), |b| b.to_string())
            };

            let rows = vec![
                Row::new(vec![Cell::from("Protocol Version"), Cell::from(str_or("protocolVersion"))]),
                Row::new(vec![Cell::from("Issuer DID"), Cell::from(str_or("issuer"))]),
                Row::new(vec![Cell::from("Snapshot Generation"), Cell::from(u64_or("snapshotGeneration"))]),
                Row::new(vec![Cell::from("Branches / Total Ops"), Cell::from(format!("{} / {} ({} RO / {} Mut)", u64_or("branchCount"), u64_or("operationCount"), u64_or("readOnlyCount"), u64_or("mutatingCount")))]),
                Row::new(vec![Cell::from("Ed25519 Key ID"), Cell::from(str_or("ed25519KeyId"))]),
                Row::new(vec![Cell::from("ML-DSA-65 Key ID"), Cell::from(str_or("mldsa65KeyId"))]),
                Row::new(vec![Cell::from("Execution Receipts"), Cell::from(u64_or("receiptCount"))]),
                Row::new(vec![Cell::from("Snapshot / Response Cache"), Cell::from(format!("snapshot={} / response={}", bool_or("snapshotCacheHit"), bool_or("responseCacheEnabled")))]),
                Row::new(vec![Cell::from("LMAX Fast-Path / IPC"), Cell::from(format!("opCache={} / preParse={} / ipc={}", bool_or("operationCacheEnabled"), bool_or("preParseResponseCache"), str_or("ipcFraming")))]),
                Row::new(vec![
                    Cell::from("CUA (M19) / Router v2"),
                    Cell::from(format!(
                        "browser={} / computer={} / router={}",
                        g.and_then(|v| v.pointer("/cua/browser/enabled")).and_then(Value::as_bool).unwrap_or(false),
                        g.and_then(|v| v.pointer("/cua/computer/enabled")).and_then(Value::as_bool).unwrap_or(false),
                        g.and_then(|v| v.pointer("/router/provider")).and_then(Value::as_str).unwrap_or("local"),
                    )),
                ]),
            ];
            render_table(
                frame,
                area,
                " GraphProtocol v1.5.0 Supergraph & PQC Telemetry ",
                &["PROPERTY", "VALUE"],
                rows,
                &[Constraint::Percentage(32), Constraint::Percentage(68)],
                state.selected,
                "GAP gateway telemetry unavailable.",
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_table(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    headers: &[&str],
    rows: Vec<Row>,
    widths: &[Constraint],
    selected: usize,
    empty_msg: &str,
) {
    let block = Block::default().borders(Borders::ALL).title(title);
    if rows.is_empty() {
        let p = Paragraph::new(empty_msg)
            .style(Style::default().fg(Color::Yellow))
            .wrap(Wrap { trim: true })
            .block(block);
        frame.render_widget(p, area);
        return;
    }

    let hdr_cells = headers.iter().map(|h| {
        Cell::from(*h).style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
    });
    let header = Row::new(hdr_cells).height(1);
    let table = Table::new(rows, widths.to_vec())
        .header(header)
        .block(block)
        .row_highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut table_state = TableState::default().with_selected(Some(selected));
    frame.render_stateful_widget(table, area, &mut table_state);
}

fn render_centered_modal(frame: &mut Frame, width: u16, height: u16, title: &str, lines: &[&str]) {
    let area = frame.area();
    let w = width.min(area.width.saturating_sub(4)).max(24);
    let h = height.min(area.height.saturating_sub(2)).max(5);
    let rect = Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    };
    frame.render_widget(Clear, rect);
    let text: Vec<Line> = lines.iter().map(|l| Line::from(Span::raw(*l))).collect();
    let modal = Paragraph::new(text)
        .wrap(Wrap { trim: false })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(title)
                .style(Style::default().fg(Color::Yellow)),
        );
    frame.render_widget(modal, rect);
}

/// Renders one deterministic TUI frame using `ratatui::backend::TestBackend`.
pub fn render_snapshot_to_string(state: &TuiState, width: u16, height: u16) -> Result<String, String> {
    let backend = TestBackend::new(width.max(40), height.max(12));
    let mut terminal =
        Terminal::new(backend).map_err(|e| format!("Failed creating test TUI backend: {e}"))?;
    terminal
        .draw(|frame| render_tui(frame, state))
        .map_err(|e| format!("Failed drawing TUI frame: {e}"))?;
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        let mut line = String::new();
        for x in 0..buf.area.width {
            line.push_str(buf[(x, y)].symbol());
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    Ok(out)
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> Result<Self, String> {
        enable_raw_mode().map_err(|e| format!("Failed enabling raw terminal mode: {e}"))?;
        let mut stdout = io::stdout();
        if let Err(e) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(format!("Failed entering alternate screen: {e}"));
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(e) => {
                let mut err_out = io::stdout();
                let _ = execute!(err_out, LeaveAlternateScreen);
                let _ = disable_raw_mode();
                Err(format!("Failed initializing Ratatui terminal: {e}"))
            }
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

pub async fn handle_tui(
    args: TuiArgs,
    client: Option<&DesktopClient>,
    use_json: bool,
) -> Result<(), String> {
    let tab = TuiTab::from_arg(&args.tab);
    let snapshot = fetch_snapshot(client).await;
    let mut state = TuiState::new(tab, snapshot);

    if args.once {
        if use_json {
            print_json_ok(&json!({
                "tab": tab.title(),
                "instances": state.snapshot.instances.len(),
                "containers": state.snapshot.containers.len(),
                "images": state.snapshot.images.len(),
                "builders": state.snapshot.builders.len(),
                "pods": state.snapshot.pods.len(),
                "sandboxes": state.snapshot.sandboxes.len(),
                "gapStatus": state.snapshot.gap_status,
                "errors": state.snapshot.errors,
            }));
        } else {
            let rendered = render_snapshot_to_string(&state, 120, 32)?;
            print!("{rendered}");
        }
        return Ok(());
    }

    let refresh_every = Duration::from_millis(args.refresh_ms.clamp(500, 30_000));
    let mut guard = TerminalGuard::enter()?;
    let mut last_refresh = Instant::now();

    loop {
        guard
            .terminal
            .draw(|f| render_tui(f, &state))
            .map_err(|e| format!("TUI draw error: {e}"))?;

        if event::poll(Duration::from_millis(120)).map_err(|e| format!("TUI event poll error: {e}"))?
        {
            if let Event::Key(key) =
                event::read().map_err(|e| format!("TUI event read error: {e}"))?
            {
                if key.kind == KeyEventKind::Press {
                    match handle_key_event(&mut state, key) {
                        TuiEffect::Quit => break,
                        TuiEffect::Refresh => {
                            state.snapshot = fetch_snapshot(client).await;
                            state.clamp_selection();
                            state.status_line =
                                format!("Snapshot refreshed at {}", state.snapshot.fetched_at);
                            last_refresh = Instant::now();
                        }
                        TuiEffect::InvokeOp { op_name, args } => {
                            match gap_call(
                                client,
                                "mutation",
                                &op_name,
                                args,
                                Duration::from_secs(30),
                            )
                            .await
                            {
                                Ok(_) => {
                                    state.snapshot = fetch_snapshot(client).await;
                                    state.clamp_selection();
                                    state.status_line = format!("{op_name} completed.");
                                }
                                Err(e) => {
                                    state.status_line = format!("{op_name} failed: {e}");
                                }
                            }
                            last_refresh = Instant::now();
                        }
                        TuiEffect::None => {}
                    }
                }
            }
        }

        if last_refresh.elapsed() >= refresh_every {
            state.snapshot = fetch_snapshot(client).await;
            state.clamp_selection();
            last_refresh = Instant::now();
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot() -> TuiSnapshot {
        TuiSnapshot {
            instances: vec![
                json!({ "name": "default", "status": "Running", "runtime": "docker", "arch": "aarch64", "cpus": 4 }),
                json!({ "name": "k3s-dev", "status": "Stopped", "runtime": "docker", "arch": "aarch64", "cpus": 2 }),
            ],
            containers: vec![
                json!({ "Id": "c1", "Names": "/api-web", "Image": "nginx:1.27", "State": "running", "Status": "Up 5m" }),
                json!({ "Id": "c2", "Names": "/redis", "Image": "redis:7", "State": "exited", "Status": "Exited" }),
            ],
            images: vec![
                json!({ "Repository": "nginx", "Tag": "1.27", "Id": "sha256:abc", "Size": "192MB" }),
            ],
            builders: vec![json!({ "name": "default" })],
            pods: vec![
                json!({ "name": "coredns-1", "namespace": "kube-system", "status": "Running", "ready": "1/1" }),
            ],
            sandboxes: vec![
                json!({ "id": "sb-1", "name": "agent-fix", "status": "running", "image": "ubuntu:24.04", "repoPath": "/repo", "containerId": "cid-sb-1" }),
            ],
            gap_status: Some(json!({
                "protocolVersion": "1.5.0",
                "issuer": "did:web:localhost:colima-ui",
                "snapshotGeneration": 1,
                "branchCount": 8,
                "operationCount": 310,
                "readOnlyCount": 158,
                "mutatingCount": 145,
                "ed25519KeyId": "ed-1",
                "mldsa65KeyId": "pq-1",
                "receiptCount": 4,
                "snapshotCacheHit": true,
                "responseCacheEnabled": false,
                "operationCacheEnabled": true,
                "preParseResponseCache": false,
                "ipcFraming": "gapb-v1+ndjson",
            })),
            errors: Vec::new(),
            fetched_at: "12:00:00 UTC".to_owned(),
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn keybindings_navigate_filter_confirm_and_quit() {
        let mut st = TuiState::new(TuiTab::Overview, sample_snapshot());
        assert_eq!(st.tab, TuiTab::Overview);
        assert_eq!(st.selected, 0);

        // Move down & wrap clamping
        handle_key_event(&mut st, key(KeyCode::Char('j')));
        assert_eq!(st.selected, 1);
        handle_key_event(&mut st, key(KeyCode::Char('j')));
        assert_eq!(st.selected, 1);

        // Switch to Containers via '2'
        handle_key_event(&mut st, key(KeyCode::Char('2')));
        assert_eq!(st.tab, TuiTab::Containers);
        assert_eq!(st.filtered_row_count(), 2);

        // Filter to 'redis'
        handle_key_event(&mut st, key(KeyCode::Char('/')));
        for ch in "redis".chars() {
            handle_key_event(&mut st, key(KeyCode::Char(ch)));
        }
        handle_key_event(&mut st, key(KeyCode::Enter));
        assert_eq!(st.filtered_row_count(), 1);

        // 'x' opens confirm dialog; 'n' cancels; 'x' then 'y' emits InvokeOp
        assert_eq!(handle_key_event(&mut st, key(KeyCode::Char('x'))), TuiEffect::None);
        assert!(st.pending_confirm.is_some());
        handle_key_event(&mut st, key(KeyCode::Char('n')));
        assert!(st.pending_confirm.is_none());

        handle_key_event(&mut st, key(KeyCode::Char('x')));
        match handle_key_event(&mut st, key(KeyCode::Char('y'))) {
            TuiEffect::InvokeOp { op_name, args } => {
                assert_eq!(op_name, "stopContainer");
                assert_eq!(args["containerId"], "c2");
            }
            other => panic!("expected InvokeOp, got {other:?}"),
        }

        // Toggle help overlay
        handle_key_event(&mut st, key(KeyCode::Char('?')));
        assert!(st.show_help);
        handle_key_event(&mut st, key(KeyCode::Esc));
        assert!(!st.show_help);

        // Quit
        assert_eq!(handle_key_event(&mut st, key(KeyCode::Char('q'))), TuiEffect::Quit);
    }

    #[test]
    fn renders_all_tabs_and_overlays_without_panics_via_test_backend() {
        for (w, h) in [(80, 24), (140, 40)] {
            for tab in TuiTab::ALL {
                let st = TuiState::new(tab, sample_snapshot());
                let out = render_snapshot_to_string(&st, w, h).expect("render frame");
                assert!(out.contains("ColimaUI TUI (GAP v1.5.0)"));
                if tab == TuiTab::Gap {
                    assert!(out.contains("310"));
                    assert!(out.contains("ML-DSA-65"));
                }
            }

            let mut modal_st = TuiState::new(TuiTab::Overview, sample_snapshot());
            modal_st.show_help = true;
            let help_out = render_snapshot_to_string(&modal_st, w, h).expect("render help modal");
            assert!(help_out.contains("Keybindings"));
        }
    }
}
