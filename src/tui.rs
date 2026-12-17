//! Local decision model TUI. See docs/guides/tui-spec.md.

use std::io::{self, IsTerminal, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{
    Block, Borders, Cell, HighlightSpacing, Paragraph, Row, Table, TableState, Wrap,
};
use ratatui::{Frame, Terminal};
use serde_json::Value;

use crate::cache::{
    COREML_MULTILINGUAL_ID, KEV_4B_MLX_ID, KEV_MLX_ID, VISION_MPS_ID, VON_MPS_ID, is_decider,
};
use crate::catalog::{self, Candidate, Profile};
use crate::config::{AppConfig, Device};
use crate::hardware::{self, Hardware};

const SAMPLE_WIDTH: u16 = 110;
const SAMPLE_HEIGHT: u16 = 36;
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SnapshotHost {
    Mac,
    Windows,
    Linux,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Screen {
    Browse,
    Detail,
    Deployment,
    Service,
    Help,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SampleDeployment {
    Downloading,
    Failed,
    Cancelled,
}

#[derive(Debug)]
pub enum Action {
    Up {
        model: String,
        device: Device,
    },
    Uninstall {
        model: String,
    },
    Stop,
    Bench,
    Compare,
    Request {
        task: Option<String>,
        incarnation: String,
    },
}

#[derive(Debug, Clone)]
pub struct Selection {
    pub model: Option<String>,
    pub profile: Profile,
    pub task: crate::recommendation::Task,
    pub language: crate::recommendation::Language,
    pub decision_types: Vec<crate::recommendation::DecisionType>,
}
impl Default for Selection {
    fn default() -> Self {
        Self {
            model: None,
            profile: Profile::Balanced,
            task: crate::recommendation::Task::Decision,
            language: crate::recommendation::Language::Any,
            decision_types: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServiceInfo {
    pub isolation: crate::config::IsolationMode,
    pub incarnation: String,
    pub model: String,
    pub port: u16,
    pub device: String,
    pub log_path: PathBuf,
}

pub struct ExampleResult {
    pub incarnation: String,
    pub extraction: bool,
    pub value: Value,
}

pub enum TaskInput {
    Request {
        path: PathBuf,
        body: Value,
    },
    Suite {
        path: PathBuf,
        scope: crate::evaluation::SuiteScope,
        bytes: Vec<u8>,
    },
}

impl TaskInput {
    pub fn suite(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).context("reading task suite")?;
        let scope = crate::evaluation::scope_from_bytes(&bytes)?;
        Ok(Self::Suite {
            path: path.to_owned(),
            scope,
            bytes,
        })
    }

    fn read(path: PathBuf) -> Result<Self> {
        if !std::fs::metadata(&path)
            .context("opening the input file")?
            .is_file()
        {
            bail!("choose a regular input file");
        }
        let bytes = std::fs::read(&path).context("reading the input file")?;
        let body: Value = serde_json::from_slice(&bytes).context("parsing input JSON")?;
        if body.get("cases").is_some() || body.get("schema_version").is_some() {
            let scope = crate::evaluation::scope_from_bytes(&bytes)?;
            return Ok(Self::Suite { path, scope, bytes });
        }
        if !body.is_object() {
            bail!("expected a JSON request object or a labeled task suite");
        }
        Ok(Self::Request { path, body })
    }

    fn request(&self) -> Option<&Value> {
        match self {
            Self::Request { body, .. } => Some(body),
            Self::Suite { .. } => None,
        }
    }

    fn label(&self) -> String {
        let path = match self {
            Self::Request { path, .. } | Self::Suite { path, .. } => path,
        };
        let filename = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let filename = filename.replace(char::is_control, " ");
        match self {
            Self::Request { .. } => format!("Request: {filename}"),
            Self::Suite { scope, .. } => format!("Suite: {filename} ({} cases)", scope.cases),
        }
    }
}

enum TaskView {
    Import { path: String, error: Option<String> },
    Plan(Value),
    Results { summary: Value, selected: usize },
}

impl Screen {
    fn next(self) -> Self {
        match self {
            Self::Browse => Self::Detail,
            Self::Detail => Self::Deployment,
            Self::Deployment => Self::Service,
            Self::Service => Self::Help,
            Self::Help => Self::Browse,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Filter {
    All,
    Ready,
    Candidates,
}

impl Filter {
    fn next(self) -> Self {
        match self {
            Self::All => Self::Ready,
            Self::Ready => Self::Candidates,
            Self::Candidates => Self::All,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Ready => "Ready",
            Self::Candidates => "Candidates",
        }
    }
}

struct App {
    hardware: Hardware,
    models: Vec<Candidate>,
    device: Device,
    isolation: crate::config::IsolationMode,
    log_path: Option<PathBuf>,
    service: Option<ServiceInfo>,
    example: Option<ExampleResult>,
    failure: Option<String>,
    action: Option<Action>,
    show_logs: bool,
    screen: Screen,
    filter: Filter,
    profile: Profile,
    task: crate::recommendation::Task,
    language: crate::recommendation::Language,
    decision_types: Vec<crate::recommendation::DecisionType>,
    benchmarks: serde_json::Map<String, serde_json::Value>,
    input: Option<TaskInput>,
    task_view: Option<TaskView>,
    task_evaluations: serde_json::Map<String, serde_json::Value>,
    quality_shortlist: Vec<String>,
    search: String,
    editing_search: bool,
    selected: usize,
    notice: String,
    quit: bool,
    progress: Option<crate::operation::Event>,
    comparing: bool,
    live_memory: Option<serde_json::Value>,
}

impl App {
    fn new(hardware: Hardware, screen: Screen) -> Self {
        let models = catalog::candidates(&hardware);
        Self {
            hardware,
            models,
            device: Device::Cpu,
            isolation: Default::default(),
            log_path: None,
            service: None,
            example: None,
            failure: None,
            action: None,
            show_logs: false,
            screen,
            filter: Filter::All,
            profile: Profile::Balanced,
            task: crate::recommendation::Task::Decision,
            language: crate::recommendation::Language::Any,
            decision_types: Vec::new(),
            benchmarks: serde_json::Map::new(),
            input: None,
            task_view: None,
            task_evaluations: serde_json::Map::new(),
            quality_shortlist: Vec::new(),
            search: String::new(),
            editing_search: false,
            selected: 0,
            notice: "Select a READY binding; Deployment Enter starts its local service.".into(),
            quit: false,
            progress: None,
            comparing: false,
            live_memory: None,
        }
    }

    fn refresh_recommendation(&mut self, config: Option<&AppConfig>) {
        if self.live_memory.is_some() {
            self.live_memory = Some(hardware::memory_snapshot());
        }
        let mut selection = if let Some(memory) = &self.live_memory {
            crate::recommendation::select_live_with_primitives(
                &mut self.models,
                self.profile,
                self.task,
                self.language,
                self.device,
                &self.benchmarks,
                &self.decision_types,
                memory,
            )
        } else {
            crate::recommendation::select_with_primitives(
                &mut self.models,
                self.profile,
                self.task,
                self.language,
                self.device,
                &self.benchmarks,
                &self.decision_types,
            )
        };
        self.task_evaluations.clear();
        if let (Some(config), Some(TaskInput::Suite { scope, .. })) = (config, &self.input) {
            let mut config = config.clone();
            config.device = self.device;
            match crate::task_evidence::load(&config, &self.hardware, &self.models, scope) {
                Ok(records) => {
                    crate::task_evidence::apply(
                        &mut selection,
                        &mut self.models,
                        self.profile,
                        self.task,
                        self.language,
                        self.device,
                        scope,
                        &records,
                    );
                    self.task_evaluations = records;
                }
                Err(error) => self.failure = Some(format!("Task evidence: {error:#}")),
            }
        }
        if let Some(memory) = &self.live_memory {
            crate::recommendation::enforce_live_memory(&mut selection, &mut self.models, memory);
        }
        self.quality_shortlist = selection
            .comparison_scope
            .as_ref()
            .and_then(|scope| scope["shortlist"].as_array())
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        self.notice = match selection.recommended {
            Some(id) => format!(
                "Pick: {id} ({}) | {}",
                selection.recommended_device.unwrap_or("unknown"),
                self.profile.label()
            ),
            None => format!("{}: {}", self.profile.label(), selection.status),
        };
        self.selected = 0;
        self.select_saved_model(selection.recommended);
    }

    fn visible(&self) -> Vec<&Candidate> {
        let query = self.search.to_ascii_lowercase();
        self.models
            .iter()
            .filter(|model| match self.filter {
                Filter::All => true,
                Filter::Ready => model.hardware_fit == "READY",
                Filter::Candidates => model.hardware_fit == "CANDIDATE",
            })
            .filter(|model| {
                model.id.contains(&query)
                    || model.family.to_ascii_lowercase().contains(&query)
                    || model.binding.to_ascii_lowercase().contains(&query)
            })
            .collect()
    }

    fn selected_model(&self) -> Option<&Candidate> {
        self.visible().get(self.selected).copied()
    }

    fn select_saved_model(&mut self, id: Option<&str>) {
        if let Some(index) =
            id.and_then(|id| self.visible().iter().position(|model| model.id == id))
        {
            self.selected = index;
        }
    }

    fn service_extraction(&self, service: &ServiceInfo) -> bool {
        self.task == crate::recommendation::Task::Extract
            && crate::tasks::capabilities(&service.model)
                .extraction_endpoint
                .is_some()
    }

    fn shown_example(&self) -> Option<&ExampleResult> {
        let service = self.service.as_ref()?;
        self.example
            .as_ref()
            .filter(|result| !self.show_logs && result.incarnation == service.incarnation)
    }

    fn effective_device(&self) -> Device {
        if self
            .selected_model()
            .is_some_and(|model| model.integration == "BLOCKED" && model.devices.is_empty())
        {
            return Device::Auto;
        }
        if self.selected_model().is_some_and(|model| {
            model.devices == ["cpu"]
                || model.id == COREML_MULTILINGUAL_ID
                || (crate::cache::is_native_decision(&model.id) && !model.devices.contains(&"cuda"))
                || crate::cache::is_onnx(model.id)
                || crate::cache::is_native_server(model.id)
                || crate::cache::is_linux_community(model.id)
        }) {
            Device::Cpu
        } else if self.selected_model().is_some_and(|model| {
            matches!(
                model.id,
                VON_MPS_ID | KEV_MLX_ID | KEV_4B_MLX_ID | VISION_MPS_ID
            )
        }) {
            Device::Metal
        } else {
            self.device
        }
    }

    fn device_label(&self) -> &'static str {
        if self
            .selected_model()
            .is_some_and(|model| model.integration == "BLOCKED" && model.devices.is_empty())
        {
            "REVIEW"
        } else {
            self.effective_device().as_str()
        }
    }

    fn clamp_selection(&mut self) {
        self.selected = self.selected.min(self.visible().len().saturating_sub(1));
    }

    fn open_import(&mut self) {
        self.task_view = Some(TaskView::Import {
            path: String::new(),
            error: None,
        });
    }

    fn open_plan(&mut self, config: &AppConfig) {
        let Some(model) = self.selected_model() else {
            self.notice = "Select a binding to check its deployment plan.".into();
            return;
        };
        let mut config = config.clone();
        config.model = model.id.into();
        config.device = self.effective_device();
        let body = self.input.as_ref().and_then(TaskInput::request);
        match crate::fit_plan::plan(&config, body, &crate::fit_plan::Constraints::default()) {
            Ok(plan) => self.task_view = Some(TaskView::Plan(plan)),
            Err(error) => self.notice = format!("Plan: {error:#}"),
        }
    }

    fn handle_paste(&mut self, text: &str) {
        let text = text.trim_end_matches(['\r', '\n']);
        if text.chars().any(char::is_control) {
            return;
        }
        if let Some(TaskView::Import { path, error }) = &mut self.task_view {
            path.push_str(text);
            *error = None;
        } else if self.editing_search {
            self.search.push_str(text);
            self.clamp_selection();
        }
    }

    fn handle_task_key(&mut self, view: TaskView, key: KeyCode, config: &AppConfig) {
        match view {
            TaskView::Import {
                mut path,
                mut error,
            } => {
                match key {
                    KeyCode::Esc => return,
                    KeyCode::Enter => match TaskInput::read(PathBuf::from(&path)) {
                        Ok(input) => {
                            let selected = self.selected_model().map(|model| model.id);
                            let suite = matches!(input, TaskInput::Suite { .. });
                            self.input = Some(input);
                            self.example = None;
                            self.failure = None;
                            self.show_logs = false;
                            if suite {
                                self.screen = Screen::Browse;
                                self.task = crate::recommendation::Task::Decision;
                                self.decision_types.clear();
                            }
                            self.refresh_recommendation(Some(config));
                            self.select_saved_model(selected);
                            if suite {
                                self.notice =
                                    "Task suite loaded. Press c to compare model answers.".into();
                            } else {
                                self.open_plan(config);
                            }
                            return;
                        }
                        Err(failure) => error = Some(format!("{failure:#}")),
                    },
                    KeyCode::Backspace => {
                        path.pop();
                        error = None;
                    }
                    KeyCode::Char(c) if !c.is_control() => {
                        path.push(c);
                        error = None;
                    }
                    _ => {}
                }
                self.task_view = Some(TaskView::Import { path, error });
            }
            TaskView::Plan(plan) => match key {
                KeyCode::Esc => {}
                KeyCode::Char('q') => self.quit = true,
                KeyCode::Char('i') => self.open_import(),
                KeyCode::Enter if plan["eligible_for_deployment"] == true => {
                    self.screen = Screen::Deployment;
                }
                _ => self.task_view = Some(TaskView::Plan(plan)),
            },
            TaskView::Results {
                summary,
                mut selected,
            } => {
                match key {
                    KeyCode::Esc => return,
                    KeyCode::Char('q') => {
                        self.quit = true;
                        return;
                    }
                    KeyCode::Char('i') => {
                        self.open_import();
                        return;
                    }
                    KeyCode::Char('c') => {
                        self.action = Some(Action::Compare);
                        return;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        selected = (selected + 1)
                            .min(completed_models(&summary).count().saturating_sub(1));
                    }
                    KeyCode::Up | KeyCode::Char('k') => selected = selected.saturating_sub(1),
                    KeyCode::Enter => {
                        if let Some(id) = completed_models(&summary)
                            .nth(selected)
                            .and_then(|row| row["id"].as_str())
                            && self.models.iter().any(|model| model.id == id)
                        {
                            self.device = Device::Cpu;
                            self.search.clear();
                            self.filter = Filter::All;
                            self.refresh_recommendation(Some(config));
                            self.select_saved_model(Some(id));
                            self.failure = None;
                            self.show_logs = false;
                            self.screen = Screen::Deployment;
                            return;
                        }
                    }
                    _ => {}
                }
                self.task_view = Some(TaskView::Results { summary, selected });
            }
        }
    }

    fn handle_key(&mut self, key: KeyCode, config: &AppConfig) {
        if self.progress.is_some() {
            return;
        }
        if let Some(view) = self.task_view.take() {
            self.handle_task_key(view, key, config);
            return;
        }
        if self.editing_search {
            match key {
                KeyCode::Esc | KeyCode::Enter => self.editing_search = false,
                KeyCode::Backspace => {
                    self.search.pop();
                    self.clamp_selection();
                }
                KeyCode::Char(c) => {
                    self.search.push(c);
                    self.clamp_selection();
                }
                _ => {}
            }
            return;
        }
        if self.screen == Screen::Service
            && self.shown_example().is_some()
            && matches!(key, KeyCode::Esc | KeyCode::Enter)
        {
            self.example = None;
            if let Some(service) = &self.service {
                self.notice = format!("Service: {} on port {}", service.model, service.port);
            }
            return;
        }
        match key {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Tab => self.screen = self.screen.next(),
            KeyCode::Char('c') => match &self.input {
                Some(TaskInput::Suite { .. })
                    if self.task == crate::recommendation::Task::Decision =>
                {
                    self.action = Some(Action::Compare);
                }
                Some(TaskInput::Suite { .. }) => {
                    self.notice =
                        "Comparison uses decision tasks. Press t to cycle to decision.".into();
                }
                _ => self.open_import(),
            },
            KeyCode::Char('i') => self.open_import(),
            KeyCode::Char('v') => self.open_plan(config),
            KeyCode::Char('1') => self.screen = Screen::Browse,
            KeyCode::Char('2') => self.screen = Screen::Detail,
            KeyCode::Char('3') => self.screen = Screen::Deployment,
            KeyCode::Char('4') => self.screen = Screen::Service,
            KeyCode::Char('5') | KeyCode::Char('h') => self.screen = Screen::Help,
            KeyCode::Char('/') => self.editing_search = true,
            KeyCode::Char('f') => {
                self.filter = self.filter.next();
                self.selected = 0;
            }
            KeyCode::Char('r') => {
                self.profile = self.profile.next();
                self.refresh_recommendation(Some(config));
            }
            KeyCode::Char('t') => {
                self.task = self.task.next();
                self.decision_types.clear();
                self.refresh_recommendation(Some(config));
            }
            KeyCode::Char('p') => {
                use crate::recommendation::DecisionType::{Choice, Noul, Score};
                self.task = crate::recommendation::Task::Decision;
                let mask = self.decision_types.iter().fold(0, |mask, kind| {
                    mask | match kind {
                        Choice => 1,
                        Noul => 2,
                        Score => 4,
                    }
                });
                let next = (mask + 1) % 8;
                self.decision_types = [(1, Choice), (2, Noul), (4, Score)]
                    .into_iter()
                    .filter_map(|(bit, kind)| (next & bit != 0).then_some(kind))
                    .collect();
                self.refresh_recommendation(Some(config));
            }
            KeyCode::Char('g') => {
                self.language = self.language.next();
                self.refresh_recommendation(Some(config));
            }
            KeyCode::Char('d')
                if self.hardware.is_apple_silicon() || self.hardware.is_windows_x64() =>
            {
                if let Some(model) = self
                    .selected_model()
                    .filter(|model| model.integration == "BLOCKED" && model.devices.is_empty())
                {
                    self.notice = format!("REVIEW: {}", model.reason);
                } else if self.hardware.is_windows_x64() {
                    if self.selected_model().is_some_and(|model| {
                        model.integration != "RESEARCH" && model.devices.contains(&"cuda")
                    }) && !self.hardware.gpu_devices.is_empty()
                    {
                        self.device = if self.device == Device::Cuda {
                            Device::Cpu
                        } else {
                            Device::Cuda
                        };
                        self.refresh_after_device_change(config);
                        self.notice = format!("Selected device: {}", self.device.as_str());
                    } else {
                        self.notice="CUDA is unavailable for this binding or NVIDIA driver. See Detail for the tested scope.".into();
                    }
                } else {
                    if self
                        .selected_model()
                        .is_some_and(|model| model.id == COREML_MULTILINGUAL_ID)
                    {
                        self.notice =
                            "This Core ML binding uses verified CPU-only execution.".into();
                    } else if let Some(reason) = self.selected_model().and_then(|model| {
                        catalog::binding_device_runtime_review_reason_for(
                            self.hardware.os,
                            model.id,
                            "metal",
                            self.isolation,
                        )
                        .filter(|_| {
                            matches!(
                                model.id,
                                crate::cache::MODEL_ID | crate::cache::TYPED_MODEL_ID
                            )
                        })
                    }) {
                        self.notice = reason.into();
                    } else {
                        self.device = if self.device == Device::Metal {
                            Device::Cpu
                        } else {
                            Device::Metal
                        };
                        self.refresh_after_device_change(config);
                        self.notice = format!("Selected device: {}", self.device.as_str());
                    }
                }
            }
            KeyCode::Char('s') if self.screen == Screen::Service && self.service.is_some() => {
                self.action = Some(Action::Stop);
            }
            KeyCode::Char('b') if self.screen == Screen::Service && self.service.is_some() => {
                self.action = Some(Action::Bench);
            }
            KeyCode::Char('a') if self.screen == Screen::Service && self.service.is_some() => {
                let service = self.service.as_ref().unwrap();
                self.action = Some(Action::Request {
                    task: self
                        .service_extraction(service)
                        .then(|| "extract".to_owned()),
                    incarnation: service.incarnation.clone(),
                });
            }
            KeyCode::Char('l')
                if (self.screen == Screen::Service && self.service.is_some())
                    || (self.screen == Screen::Deployment && self.failure.is_some()) =>
            {
                self.example = None;
                self.show_logs = !self.show_logs;
            }
            KeyCode::Char('u') if self.screen == Screen::Deployment => {
                if let Some(model) = self
                    .selected_model()
                    .filter(|model| model.integration != "RESEARCH")
                {
                    self.action = Some(Action::Uninstall {
                        model: model.id.to_owned(),
                    });
                } else {
                    self.notice = "Research binding: no DecFit installation to remove.".into();
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(self.visible().len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
            }
            KeyCode::Enter => {
                self.screen = match self.screen {
                    Screen::Browse => Screen::Detail,
                    Screen::Detail => Screen::Deployment,
                    Screen::Deployment => {
                        if let Some((model, true)) = self
                            .selected_model()
                            .map(|model| (model.id.to_owned(), model.compatible))
                        {
                            self.action = Some(Action::Up {
                                model,
                                device: self.effective_device(),
                            });
                        } else {
                            self.notice = self
                                .selected_model()
                                .map(|model| format!("Deployment blocked: {}", model.reason))
                                .unwrap_or_else(|| "No binding is selected.".into());
                        }
                        Screen::Deployment
                    }
                    Screen::Service | Screen::Help => Screen::Browse,
                }
            }
            KeyCode::Esc => {
                if !self.search.is_empty() {
                    self.search.clear();
                    self.clamp_selection();
                } else {
                    self.screen = Screen::Browse;
                }
            }
            _ => {}
        }
    }

    fn refresh_after_device_change(&mut self, config: &AppConfig) {
        let selected = self.selected_model().map(|model| model.id);
        self.refresh_recommendation(Some(config));
        self.select_saved_model(selected);
    }
}

fn render(frame: &mut Frame<'_>, app: &App) {
    let compact = frame.area().width < 100;
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(if compact { 3 } else { 4 }),
            Constraint::Length(if compact { 4 } else { 3 }),
            Constraint::Min(10),
            Constraint::Length(4),
        ])
        .split(frame.area());
    let ram = app
        .hardware
        .memory_gib
        .map_or("unknown".into(), |n| format!("{n} GiB"));
    let disk = app
        .hardware
        .disk_free_gib
        .map_or("unknown".into(), |n| format!("{n} GiB"));
    let backend = if app.hardware.is_apple_silicon() {
        "Metal available"
    } else if app.hardware.is_windows_x64() && !app.hardware.gpu_devices.is_empty() {
        "NVIDIA detected; verify execution at deploy"
    } else if app.hardware.is_linux_x64() {
        "CPU; GPU routes under research"
    } else {
        "accelerator unverified"
    };
    let hardware_line = if compact {
        format!(
            "{} | RAM {} | disk {} | device {}",
            app.hardware.chip,
            ram,
            disk,
            app.device_label()
        )
    } else {
        format!(
            "{} | RAM {} | disk free {} | {} | {} / {}\nSelected device: {} | hardware fit and DecFit integration are separate",
            app.hardware.chip,
            ram,
            disk,
            backend,
            app.hardware.os,
            app.hardware.arch,
            app.device_label()
        )
    };
    frame.render_widget(
        Paragraph::new(hardware_line)
            .block(
                Block::default()
                    .title(" DecFit - local decision models ")
                    .borders(Borders::ALL),
            )
            .wrap(Wrap { trim: true }),
        outer[0],
    );
    let task_label = if app.decision_types.is_empty() {
        app.task.label().to_owned()
    } else {
        app.decision_types
            .iter()
            .map(|kind| kind.label())
            .collect::<Vec<_>>()
            .join("+")
    };
    let nav_line = if compact {
        format!(
            "1 Browse  2 Detail  3 Deploy  4 Service  5 Help\n{} {} {} | {} | Search: {}{}",
            app.profile.label(),
            task_label,
            app.language.label(),
            app.filter.label(),
            app.search,
            if app.editing_search { "_" } else { "" }
        )
    } else {
        format!(
            "[1 Browse] [2 Detail] [3 Deployment] [4 Service] [5 Help]   {} {} {} | {} | Search: {}{}",
            app.profile.label(),
            task_label,
            app.language.label(),
            app.filter.label(),
            app.search,
            if app.editing_search { "_" } else { "" }
        )
    };
    frame.render_widget(
        Paragraph::new(nav_line).block(Block::default().borders(Borders::ALL)),
        outer[1],
    );
    let actions = if let Some(view) = &app.task_view {
        render_task(frame, outer[2], app, view);
        match view {
            TaskView::Import { .. } => "Enter load file  Backspace erase  Esc cancel",
            TaskView::Plan(plan) if plan["eligible_for_deployment"] == true => {
                "Enter deployment  i import  Esc back  q quit"
            }
            TaskView::Plan(_) => "i import  Esc back to choose another binding  q quit",
            TaskView::Results { .. } => {
                "j/k or arrows choose  Enter deployment  Esc browse  q quit"
            }
        }
    } else {
        match app.screen {
            Screen::Browse => render_browse(frame, outer[2], app),
            Screen::Detail => render_detail(frame, outer[2], app),
            Screen::Deployment => render_deployment(frame, outer[2], app),
            Screen::Service => render_service(frame, outer[2], app),
            Screen::Help => render_help(frame, outer[2]),
        }
        match app.screen {
            Screen::Browse => {
                "Enter details  3 deploy  i import  v plan  c compare  / search  q quit"
            }
            Screen::Detail => "Enter deployment  v plan  i import  j/k move  Esc browse  q quit",
            Screen::Deployment if app.progress.is_some() => "Esc cancel  q cancel and quit  l logs",
            Screen::Deployment if app.failure.is_some() => {
                "Enter retry  l logs  Esc browse  q quit  h help"
            }
            Screen::Deployment => "Enter deploy/retry  u uninstall  Esc browse  q quit  h help",
            Screen::Service if app.shown_example().is_some() => {
                "Enter/Esc connection  a run again  s stop  q quit  h help"
            }
            Screen::Service if app.service.is_some() => {
                "a try API  s stop  b benchmark  l logs  q quit  h help"
            }
            Screen::Service => "1 browse  3 deployment  q quit  h help",
            Screen::Help => "1 browse  Tab next page  Esc browse  q quit",
        }
    };
    let status = app.input.as_ref().map_or_else(
        || app.notice.clone(),
        |input| format!("{} | {}", input.label(), app.notice),
    );
    frame.render_widget(
        Paragraph::new(format!("{status}\n{actions}"))
            .block(Block::default().title(" Status ").borders(Borders::ALL)),
        outer[3],
    );
}

fn completed_models(summary: &Value) -> impl Iterator<Item = &Value> {
    summary["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| {
            row["status"] == "completed" && row["device"] == "cpu" && row["id"].is_string()
        })
}

fn render_task(frame: &mut Frame<'_>, area: Rect, app: &App, view: &TaskView) {
    let (title, text) = match view {
        TaskView::Import { path, error } => (
            " Import a local file ",
            format!(
                "Type or paste the path to a JSON request or a labeled task suite.\nA single request checks fit. A suite uses your labels for comparison.\n\nPath: {path}_\n\n{}",
                error
                    .as_deref()
                    .unwrap_or("Enter loads the file. Esc keeps the current input.")
            ),
        ),
        TaskView::Plan(plan) => {
            let status = match plan["input"]["status"].as_str() {
                Some("verified_no_truncation") => "verified, no truncation",
                Some("rejected") => "rejected",
                Some("not_requested") => "no request",
                _ => "unknown",
            };
            let asset = match plan["assets"]["status"].as_str() {
                Some("verified_cached") => "verified in cache",
                Some("download_or_repair_required") => "download or repair needed",
                _ => "unknown",
            };
            let runtime = plan["runtime"]["status"].as_str().unwrap_or("unknown");
            let download = plan["download"]["total_bytes"].as_u64().map_or_else(
                || "unknown".into(),
                |n| format!("{:.1} MiB", n as f64 / 1_048_576.0),
            );
            let next = if plan["eligible_for_deployment"] == true {
                "Enter opens Deployment. Confirm there to start."
            } else {
                "Needs review. Esc returns to the binding list."
            };
            let reason = plan["device"]["review_reason"]
                .as_str()
                .or_else(|| {
                    (plan["candidate"]["compatible"] == false)
                        .then(|| plan["candidate"]["reason"].as_str())
                        .flatten()
                })
                .or_else(|| plan["reason"].as_str())
                .unwrap_or("");
            (
                " Deployment plan ",
                format!(
                    "{} | {} | {}\n{next}\nInput: {status}\n{}\nModel assets: {asset}\nRuntime: {}\nDownload estimate: {download}\nWarm latency / memory: unknown\n{reason}",
                    plan["model"].as_str().unwrap_or(""),
                    plan["device"]["selected"]
                        .as_str()
                        .unwrap_or("unknown device"),
                    plan["selected_endpoint"]
                        .as_str()
                        .unwrap_or("unknown endpoint"),
                    plan["input"]["reason"].as_str().unwrap_or(""),
                    runtime.replace('_', " "),
                ),
            )
        }
        TaskView::Results { summary, selected } => {
            let mut lines = Vec::new();
            let scope = match &app.input {
                Some(TaskInput::Suite { scope, .. }) => Some(scope),
                _ => None,
            };
            lines.push(format!(
                "CPU | {} case(s) | {} completed | Results for this exact suite",
                summary["suite_scope"]["cases"].as_u64().unwrap_or(0),
                completed_models(summary).count()
            ));
            for (index, row) in completed_models(summary).enumerate() {
                let id = row["id"].as_str().unwrap_or("");
                let qualifier = if summary["recommended"].as_str() == Some(id) {
                    "  RECOMMENDED"
                } else if summary["shortlist"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|v| v.as_str() == Some(id)))
                {
                    "  SHORTLIST"
                } else {
                    ""
                };
                let marker = if index == *selected { ">" } else { " " };
                lines.push(format!("{marker} {id}{qualifier}"));
                let record = serde_json::json!({"summary":{"metrics": &row["result"]["metrics"]}});
                if let Some(metrics) = scope.and_then(|scope| {
                    crate::task_evidence::describe(
                        &record,
                        scope,
                        crate::recommendation::Language::Any,
                    )
                }) {
                    lines.push(format!("  {metrics}"));
                }
            }
            if lines.len() == 1 {
                lines.push("No completed model comparison is available.".into());
            } else {
                lines.push("Enter opens Deployment for this row.".into());
            }
            (" Comparison results ", lines.join("\n"))
        }
    };
    frame.render_widget(
        Paragraph::new(text)
            .block(Block::default().title(title).borders(Borders::ALL))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_browse(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let columns = if area.width < 95 {
        None
    } else {
        Some(
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(66), Constraint::Percentage(34)])
                .split(area),
        )
    };
    let table_area = columns.as_ref().map_or(area, |columns| columns[0]);
    let visible = app.visible();
    if visible.is_empty() {
        let message = if app.search.is_empty() {
            "No models match this filter. Press f to change it."
        } else {
            "No models match. Press Esc to clear search or f to change the filter."
        };
        frame.render_widget(
            Paragraph::new(message)
                .block(
                    Block::default()
                        .title(" Model browser ")
                        .borders(Borders::ALL),
                )
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    let rows = visible.iter().map(|model| {
        let model_fit = model.hardware_fit;
        let stage = model.integration;
        let style = if stage == "ONE-CLICK" {
            Style::default().fg(Color::Green)
        } else {
            Style::default().fg(Color::Yellow)
        };
        Row::new(vec![
            Cell::from(model.id),
            Cell::from(model_fit),
            Cell::from(stage),
            Cell::from(model.selection.as_ref().map_or("", |s| {
                if app.quality_shortlist.iter().any(|id| id == model.id) {
                    "SUITE"
                } else if !s.task {
                    "OTHER"
                } else if s.language == "unknown" {
                    "UNKNOWN"
                } else if !s.eligible {
                    "REVIEW"
                } else {
                    "MATCH"
                }
            })),
        ])
        .style(style)
    });
    let table = Table::new(
        rows,
        [
            Constraint::Percentage(52),
            Constraint::Length(11),
            Constraint::Length(12),
            Constraint::Length(7),
        ],
    )
    .header(
        Row::new(["Model / binding", "Host fit", "DecFit", "Scope"])
            .style(Style::default().add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .title(format!(" Model browser ({}) ", visible.len()))
            .borders(Borders::ALL),
    )
    .row_highlight_style(
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    )
    .highlight_symbol("> ")
    .highlight_spacing(HighlightSpacing::Always);
    let mut state = TableState::default().with_selected(Some(app.selected));
    frame.render_stateful_widget(table, table_area, &mut state);
    let Some(columns) = columns else {
        return;
    };
    let detail = app.selected_model().map_or_else(
        || "No model matches this filter. Press Esc to clear search.".to_owned(),
        |model| format!(
            "{}\n\nFamily: {}\nPath: {}\nFit: {}\nDecFit: {}\nLicense: {}\nDownload: {}\n\nQuality: see detail\nLatency: {}\n\n{}\n\nEnter: model detail",
            model.id, model.family, model.binding, model.hardware_fit,
            model.integration, model.license,
            model.download_bytes.map_or("unknown".into(), |n| format!("{} MiB", n / 1024 / 1024)),
            model.latency_evidence, model.limitation
        ),
    );
    frame.render_widget(
        Paragraph::new(detail)
            .block(
                Block::default()
                    .title(" Selected model ")
                    .borders(Borders::ALL),
            )
            .wrap(Wrap { trim: true }),
        columns[1],
    );
}

fn render_detail(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let text = app.selected_model().map_or_else(
        || "No model selected. Return to Browse and clear the filter.".to_owned(),
        |model| {
            let cap = model.capabilities;
            let extraction=app.task==crate::recommendation::Task::Extract;
            let endpoint=if extraction {cap.extraction_endpoint.unwrap_or("unknown extraction endpoint")}else{cap.endpoint};
            let limits=if extraction {cap.extract_limits.map(|v|format!("row {} / request {} tokens; questions {}; labels {}; Unicode codepoint offsets; overflow rejected",v.row_tokens,v.request_tokens,v.questions,v.labels)).unwrap_or_else(||"unknown extraction limits".into())}else{cap.limit_summary()};
            let devices = if model.devices.is_empty() { if model.integration == "BLOCKED" {"REVIEW"} else {"unknown"}.into() } else { model.devices.join(",") };
            let fit = model.selection.as_ref().map_or("not evaluated", |fit| {
                if !fit.task { "requested task/primitives mismatch" }
                else if fit.language == "unknown" { "requested language unknown" }
                else if !fit.eligible && model.compatible { fit.reason }
                else if !fit.eligible { model.reason.as_str() }
                else { "eligible; quality unknown" }
            });
            if area.height <= 14 {
                format!("MODEL: {}\nPRIMITIVES: {} | INPUT: {}\nDECFIT: {} | FIT: {}\nDEVICE: {} | PRECISION: {}\nAUTO: {}\n{}LIMITS: {}\nLANGUAGE: {}\nTASK SUITE: {}",
                    model.id, cap.primitives(), cap.input, model.integration, model.hardware_fit,
                    devices, model.precision, fit,
                    if extraction {format!("API: {endpoint}\n")}else{String::new()},
                    limits, if cap.language_scope.is_empty() { "unknown".into() } else { cap.language_scope.join(",") }, task_summary(app,model).unwrap_or_else(||"unmeasured; general quality unknown".into()))
            } else {
                format!("MODEL: {} | FAMILY: {}\nBINDING: {}\nPRIMITIVES: {} | INPUT: {}\nENDPOINT: {}\nDEVICE: {} | PRECISION: {}\nHOST FIT: {} | RAM guide: {} GiB | disk guide: {} GiB\nDECFIT: {} | DOWNLOAD: {}\nLIMITS: {}\nLANGUAGE SCOPE: {}\nLANGUAGE SOURCE: {}\nLANGUAGE EVIDENCE: {}\nQUALITY EVIDENCE: {}\nSELECTION: {}\nSOURCE: {}\nLICENSE: {} | REVISION: {}\nBINDING LIMITS: {}\nEnter opens deployment. READY runs the real flow; research stays blocked.",
                    model.id, model.family, model.binding, cap.primitives(), cap.input, endpoint,
                    devices, model.precision, model.hardware_fit, model.minimum_memory_gib.unwrap_or(0),
                    model.minimum_disk_gib, model.integration,
                    model.download_bytes.map_or("unknown".into(), |n| format!("{} MiB", n / 1024 / 1024)),
                    limits, if cap.language_scope.is_empty() { "unknown".into() } else { cap.language_scope.join(",") },
                    cap.language_source, cap.language, task_summary(app,model).map_or_else(||model.quality_evidence.to_owned(), |summary|format!("{summary}; general quality unknown")),
                    model.selection.as_ref().map_or(model.latency_evidence, |s| s.reason),
                    model.source, model.license, model.revision.as_deref().unwrap_or("not pinned by DecFit"), model.limitation)
            }
        },
    );
    frame.render_widget(
        Paragraph::new(text)
            .block(
                Block::default()
                    .title(" Model detail - evidence before ranking ")
                    .borders(Borders::ALL),
            )
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn task_summary(app: &App, model: &Candidate) -> Option<String> {
    let Some(TaskInput::Suite { scope, .. }) = &app.input else {
        return None;
    };
    match app.task_evaluations.get(model.id) {
        Some(record) => crate::task_evidence::describe(record, scope, app.language),
        None => Some(format!(
            "{}: no current local result for this model/device",
            scope.id
        )),
    }
}

fn render_deployment(frame: &mut Frame<'_>, area: Rect, app: &App) {
    if let Some(progress) = &app.progress {
        let bytes = match (progress.received, progress.total) {
            (Some(received), Some(total)) => format!(
                "{}: {received}/{total} bytes ({:.1}%)",
                progress.asset.as_deref().unwrap_or("asset"),
                received as f64 * 100.0 / total.max(1) as f64
            ),
            _ => "File/byte progress appears during managed downloads.".into(),
        };
        let text = if app.show_logs {
            log_tail(&progress.log_path, area.height.saturating_sub(5) as usize)
        } else {
            let action = if app.comparing {
                "Comparing two CPU bindings".to_owned()
            } else {
                format!(
                    "Deploying: {}",
                    app.selected_model().map_or("unknown", |m| m.id)
                )
            };
            format!(
                "{action}\nStage: {} | elapsed {:.1}s\n{}\n\n{}\n\nLog: {}\nEsc: cancel | q: cancel and quit | l: log\nModel/device changes and duplicate submissions are disabled.",
                progress.stage,
                progress.elapsed_ms as f64 / 1000.0,
                bytes,
                format!(
                    "{}{}",
                    progress.message,
                    progress
                        .diagnostic
                        .as_ref()
                        .map_or(String::new(), |d| format!(
                            "\nCode: {}\nNext: {}",
                            d.code, d.next_action
                        ))
                ),
                progress.log_path.display()
            )
        };
        frame.render_widget(
            Paragraph::new(text)
                .block(
                    Block::default()
                        .title(if app.comparing {
                            " Comparison progress "
                        } else {
                            " Deployment progress "
                        })
                        .borders(Borders::ALL),
                )
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    let Some(model) = app.selected_model() else {
        frame.render_widget(
            Paragraph::new("No selected model.").block(Block::default().borders(Borders::ALL)),
            area,
        );
        return;
    };
    let text = if let Some(failure) = &app.failure {
        if app.show_logs {
            log_tail(
                app.log_path
                    .as_deref()
                    .unwrap_or(std::path::Path::new("decfit-server.log")),
                area.height.saturating_sub(4) as usize,
            )
        } else {
            format!("DEPLOYMENT FAILED: {}\n{}", model.id, failure)
        }
    } else if area.height <= 14 {
        let gate = if model.compatible {
            "READY: Enter deploys this binding.".to_owned()
        } else if model.integration == "RESEARCH" {
            "BLOCKED: research binding; Enter cannot install.".to_owned()
        } else {
            format!("BLOCKED: {}; Enter cannot install.", model.reason)
        };
        let uninstall = if model.integration == "RESEARCH" {
            "u: unavailable for research bindings"
        } else {
            "u: uninstall this managed binding"
        };
        format!(
            "Model: {}\nDevice: {} | download: {} | license: {}\n1 Detect hardware\n2 Show model, license, size and limits\n3 Download pinned assets with resume\n4 Verify hashes and identity\n5 Start local service; verify actual device\n6 Verify selected model task\n7 Show endpoint, logs, status and stop\n{}\n{}",
            model.id,
            app.device_label(),
            model
                .download_bytes
                .map_or("unknown".into(), |n| format!("{} MiB", n / 1024 / 1024)),
            model.license,
            gate,
            uninstall
        )
    } else {
        let gate = if model.compatible {
            "READY: Enter downloads, verifies and runs the selected binding.".to_owned()
        } else if model.integration == "RESEARCH" {
            "BLOCKED: this binding lacks pinned assets, runtime integration or smoke tests."
                .to_owned()
        } else {
            format!("BLOCKED: {}", model.reason)
        };
        let uninstall = if model.integration == "RESEARCH" {
            "u: unavailable for research bindings."
        } else {
            "u: uninstall this managed binding."
        };
        format!(
            "Selected: {}\nBinding: {}\nDevice: {}\nDownload: {}\nLicense: {}\nSource: {}\nLimit: {}\n\nONE-CLICK STAGES\n  1  Detect hardware and runtime support\n  2  Check license, size, quality and limits\n  3  Download pinned weights and runtime with resume\n  4  Verify SHA-256 and model/runtime identity\n  5  Start loopback service and confirm actual device\n  6  Verify selected model task and response\n  7  Show endpoint, SDK/curl example, status and stop\n\n{}\n\n{}",
            model.id,
            model.binding,
            app.device_label(),
            model
                .download_bytes
                .map_or("unknown".into(), |n| format!("{} MiB", n / 1024 / 1024)),
            model.license,
            model.source,
            model.limitation,
            gate,
            uninstall
        )
    };
    frame.render_widget(
        Paragraph::new(text)
            .block(
                Block::default()
                    .title(" Deployment plan ")
                    .borders(Borders::ALL),
            )
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn render_service(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let text = match &app.service {
        Some(service) if app.show_logs => format!(
            "RUNNING: {} / actual device {}\nLog: {}\n\n{}\n\nl: connection view | s: stop service",
            service.model,
            service.device,
            service.log_path.display(),
            log_tail(&service.log_path, if area.height <= 14 { 6 } else { 16 })
        ),
        Some(service) if app.shown_example().is_some() => {
            let result = app.shown_example().unwrap();
            let caps = crate::tasks::capabilities(&service.model);
            let endpoint = if result.extraction {
                caps.extraction_endpoint.unwrap_or(caps.endpoint)
            } else {
                caps.endpoint
            };
            format!(
                "EXAMPLE RESPONSE\nModel: {} | device: {}\nAPI: https://127.0.0.1:{}{}\n\n{}\n\nFor full JSON, run the request command on the connection view.",
                service.model,
                service.device,
                service.port,
                endpoint,
                example_summary(&result.value)
            )
        }
        Some(service) => {
            let caps = crate::tasks::capabilities(&service.model);
            let extraction = app.service_extraction(service);
            let endpoint = if extraction {
                caps.extraction_endpoint.unwrap()
            } else {
                caps.endpoint
            };
            let mut request = crate::tasks::request_command(
                &service.model,
                service.port,
                app.hardware.is_windows_x64(),
                service.log_path.parent(),
            );
            if extraction {
                request.push_str(" --task extract");
            }
            let failure = app
                .failure
                .as_deref()
                .map(|failure| format!("Last action: {failure}\n"))
                .unwrap_or_default();
            if area.height <= 14 {
                format!(
                    "RUNNING: {}\nActual device: {} / {}\nEndpoint: https://127.0.0.1:{}{}\n{}Tasks: {}\n\nTry the API: press a\nJSON: {}\nFor your input, add --file request.json",
                    service.model,
                    service.device,
                    service.isolation.as_str(),
                    service.port,
                    endpoint,
                    failure,
                    caps.tasks.join(", "),
                    request
                )
            } else {
                format!(
                    "RUNNING\nModel: {}\nActual device: {} / {}\nTasks: {}\nEndpoint: https://127.0.0.1:{}{}\n{}Base URL: https://127.0.0.1:{}\nAuthenticated: /health | /v1/models\nLog: {}\n\nTry the API: press a\n\nJSON response in your terminal:\n{}\nFor your input, add --file request.json.",
                    service.model,
                    service.device,
                    service.isolation.as_str(),
                    caps.tasks.join(", "),
                    service.port,
                    endpoint,
                    failure,
                    service.port,
                    service.log_path.display(),
                    request
                )
            }
        }
        None => format!(
            "No DecFit-managed service is running.\n\nBrowse READY bindings, open Deployment, then press Enter.\nThe TUI will run the pinned download, verified runtime and task check.\n\nAfter success, this page shows the endpoint, actual device, logs and stop action.\n\n{}",
            app.failure
                .as_deref()
                .unwrap_or("Deploy an integrated binding to start its local API.")
        ),
    };
    frame.render_widget(
        Paragraph::new(text)
            .block(
                Block::default()
                    .title(" Local service & connection ")
                    .borders(Borders::ALL),
            )
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn example_summary(value: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(answers) = value["answers"].as_object() {
        lines.extend(answers.iter().take(4).filter_map(|(id, answer)| {
            if let Some(choice) = answer["choice"].as_str() {
                let probability = answer["probabilities"][choice]
                    .as_f64()
                    .map(|p| format!(" (model probability {:.1}%)", p * 100.0))
                    .unwrap_or_default();
                Some(format!("{id}: {choice}{probability}"))
            } else if let Some(noul) = answer["noul"].as_f64() {
                Some(format!("{id}: {:.1}% yes", noul * 100.0))
            } else {
                answer["score"]
                    .as_f64()
                    .map(|score| format!("{id}: score {score:.3}"))
            }
        }));
    } else if let Some(option) = value["choice"]["option"].as_str() {
        lines.push(format!("Selected option: {option}"));
    } else if let Some(first) = value["results"].as_array().and_then(|rows| rows.first()) {
        if let (Some(label), Some(score)) = (first["label"].as_str(), first["score"].as_f64()) {
            lines.push(format!("Top label: {label} (score {score:.3})"));
        } else if let (Some(index), Some(score)) =
            (first["index"].as_u64(), first["relevance_score"].as_f64())
        {
            lines.push(format!(
                "Top document index: {index} (relevance {score:.3})"
            ));
        }
    } else {
        if let Some(spans) = value["spans"].as_object() {
            lines.extend(spans.iter().take(2).filter_map(|(id, spans)| {
                let spans = spans.as_array()?;
                let label = spans.first().and_then(|first| first["label"].as_str());
                let detail = label
                    .map(|label| format!(" (first: {label})"))
                    .unwrap_or_default();
                Some(format!("{id}: {} span(s){detail}", spans.len()))
            }));
        }
        if let Some(sets) = value["sets"].as_object() {
            lines.extend(sets.iter().take(2).filter_map(|(id, set)| {
                let selected = set["selected"].as_array()?;
                let labels = selected
                    .iter()
                    .take(4)
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                Some(format!(
                    "{id}: {} label(s) selected. {labels}",
                    selected.len()
                ))
            }));
        }
    }
    if lines.is_empty() {
        "Response received. Use the request command to inspect its JSON.".into()
    } else {
        lines.join("\n")
    }
}

fn log_tail(path: &std::path::Path, lines: usize) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return "Log file is not available.".into();
    };
    let size = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    if file
        .seek(SeekFrom::Start(size.saturating_sub(16 * 1024)))
        .is_err()
    {
        return "Could not read service log.".into();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return "Could not read service log.".into();
    }
    let text = String::from_utf8_lossy(&bytes);
    text.lines()
        .rev()
        .take(lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|line| line.chars().take(100).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_help(frame: &mut Frame<'_>, area: Rect) {
    let text = if area.height <= 14 {
        "FIRST USE: 1 pick a READY row; 3 then Enter deploys; a tries the API\n1-5 / Tab: pages; j/k/arrows: models\ni: import request or labeled suite; v: plan for the highlighted model\nc: compare CPU bindings; choose a result, then Enter for Deployment\n/: search; f: filter; r: profile; t: task; g: language; p: primitives\nd: device preference or REVIEW reason\nu: uninstall the selected managed binding on Deployment\na: send example; s: stop; b: benchmark; l: logs\nEsc: cancel / Browse; q: cancel then quit\nREADY: integrated; CANDIDATE: research; REVIEW: blocked; MOCK: stub"
    } else {
        "FIRST USE\nPick a READY row, press 3 then Enter to deploy, and press a on Service to try the API.\nFor your own input, press i and enter the path to a JSON request or labeled suite.\nA request opens the plan. For a suite, press c, choose a result, then Enter for Deployment.\n\nKEYS\n  1-5 / Tab   Browse, Detail, Deployment, Service, Help\n  j/k or arrows   Move among model bindings\n  i / v      Import a file or check the highlighted model's deployment plan\n  /          Search name, family or backend; Enter to finish\n  f          Filter All / Ready / Candidates\n  r          Balanced: RAM gate; Fastest: comparable local probe; Quality: local suite or unknown
  t / g      Cycle decision/rerank/classify/vision/extract task / language scope; all rows remain visible\n  p          Cycle exact choice/noul/score combinations; switches to decision\n  d          Change device preference; show REVIEW reason for blocked routes\n  Enter      Open next view; on Deployment, install and start a READY binding\n  u          Uninstall selected integrated binding on Deployment\n  c          Compare two admitted CPU bindings with an imported suite or --suite; Esc/q cancels\n  a / s / b / l  Send the example, stop, benchmark or view logs from Service\n  Esc        Cancel deployment; otherwise clear search / Browse\n  q          Cancel unfinished deployment, then quit; ready service stays running\n\nSTATUS LABELS\n  READY       DecFit can install and verify this binding on the host\n  CANDIDATE   Upstream path is under review; integration is pending\n  REVIEW      Host resources/runtime requirements or selected enhanced mode are not met\n  MOCK        This platform is a placeholder\n\nQuality gives no winner without comparable evidence. RAM gate includes 4 GiB system reserve. Unified peak is unknown."
    };
    frame.render_widget(
        Paragraph::new(text)
            .block(
                Block::default()
                    .title(" Help & product contract ")
                    .borders(Borders::ALL),
            )
            .wrap(Wrap { trim: true }),
        area,
    );
}

pub fn snapshot(
    screen: Screen,
    selected_model: Option<&str>,
    compact: bool,
    sample_running: bool,
    sample_response: bool,
    sample_deployment: Option<SampleDeployment>,
    profile: Profile,
    task: crate::recommendation::Task,
    language: crate::recommendation::Language,
    decision_types: &[crate::recommendation::DecisionType],
    snapshot_host: SnapshotHost,
) -> Result<()> {
    let hardware = Hardware {
        os: "macos",
        arch: "aarch64",
        os_version: Some("27.0".into()),
        host_fingerprint: Some("test-host".into()),
        chip: "Apple M4 Pro (sample)".into(),
        memory_gib: Some(48),
        disk_free_gib: Some(120),
        accelerator: "Metal (sample)".into(),
        apple_clang_available: Some(true),
        decider_bundle_error: None,
        native_runtime_error: None,
        gpu_devices: Vec::new(),
        onnx_runtime_error: None,
    };
    let mut hardware = hardware;
    if snapshot_host == SnapshotHost::Windows {
        hardware.os = "windows";
        hardware.arch = "x86_64";
        hardware.os_version = Some("10.0.26200 (sample)".into());
        hardware.chip = "Intel i9-13900K (sample)".into();
        hardware.memory_gib = Some(64);
        hardware.accelerator = "NVIDIA RTX 4090 / 24 GiB (sample)".into();
        hardware.apple_clang_available = None;
        hardware.gpu_devices =
            vec![serde_json::json!({"name":"RTX 4090 (sample)","total_vram_bytes":25769803776u64})];
    }
    if snapshot_host == SnapshotHost::Linux {
        hardware.os = "linux";
        hardware.arch = "x86_64";
        hardware.os_version = Some("Ubuntu 24.04.3 (sample)".into());
        hardware.chip = "Intel N100 (sample)".into();
        hardware.memory_gib = Some(15);
        hardware.accelerator = "Linux native CPU (sample)".into();
        hardware.apple_clang_available = None;
    }
    let mut app = App::new(hardware, screen);
    app.device = if snapshot_host != SnapshotHost::Mac {
        Device::Cpu
    } else {
        Device::Metal
    };
    app.profile = profile;
    app.task = task;
    app.language = language;
    app.decision_types = decision_types.to_vec();
    app.refresh_recommendation(None);
    if let Some(sample) = sample_deployment {
        match sample {
            SampleDeployment::Downloading => {
                app.progress = Some(crate::operation::Event {
                    stage: "model_download".into(),
                    message: "Downloading pinned model weights".into(),
                    asset: Some("model.gguf".into()),
                    received: Some(256_000_000),
                    total: Some(1_024_000_000),
                    elapsed_ms: 12_500,
                    stage_elapsed_ms: 12_500,
                    stage_durations_ms: Default::default(),
                    log_path: PathBuf::from("<cache>/logs/operation.log"),
                    outcome: None,
                    diagnostic: None,
                });
                app.notice = "Deployment in progress. Esc cancels; q cancels and exits.".into();
            }
            SampleDeployment::Failed | SampleDeployment::Cancelled => {
                let cancelled = matches!(sample, SampleDeployment::Cancelled);
                let diagnostic = crate::diagnostics::Diagnostic::new(
                    if cancelled {
                        crate::diagnostics::Fault::Cancelled
                    } else {
                        crate::diagnostics::Fault::RuntimeMissing
                    },
                    if cancelled {
                        "Cancelled; owned processes cleaned."
                    } else {
                        "Pinned runtime is missing."
                    },
                    "runtime",
                    selected_model,
                );
                app.failure = Some(format!(
                    "Stage: {}\n{}\nCode: {}\nNext: {}\nLog: <cache>/logs/operation.log\nVerified assets and partial downloads are retained.",
                    diagnostic.stage, diagnostic.message, diagnostic.code, diagnostic.next_action
                ));
                app.log_path = Some(PathBuf::from("<cache>/logs/operation.log"));
            }
        }
    }
    if sample_running {
        app.service = Some(ServiceInfo {
            isolation: Default::default(),
            incarnation: "snapshot".into(),
            model: selected_model.unwrap_or("laya-multilingual").to_owned(),
            port: 11436,
            device: if snapshot_host != SnapshotHost::Mac
                || selected_model.is_some_and(|id| {
                    crate::cache::is_onnx(id) || is_decider(id) || id == COREML_MULTILINGUAL_ID
                }) {
                "cpu"
            } else {
                "metal"
            }
            .to_owned(),
            log_path: PathBuf::from("<sample cache>/decfit-server.log"),
        });
        app.notice = "Sample running service; no process was started.".into();
        if sample_response {
            let service = app.service.as_ref().unwrap();
            let extraction = app.service_extraction(service);
            let value = if extraction {
                serde_json::json!({
                    "spans":{"pii":[{"label":"PERSON"},{"label":"EMAIL_ADDRESS"}]},
                    "sets":{"issues":{"selected":["billing","shipping"]}}
                })
            } else {
                serde_json::json!({
                    "answers":{"intent":{"type":"choice","choice":"refund",
                                          "probabilities":{"refund":0.92,"other":0.08}}}
                })
            };
            app.example = Some(ExampleResult {
                incarnation: service.incarnation.clone(),
                extraction,
                value,
            });
            app.notice = "Sample API response. No request was sent.".into();
        }
    }
    if let Some(id) = selected_model {
        app.selected = app
            .models
            .iter()
            .position(|model| model.id == id)
            .ok_or_else(|| anyhow::anyhow!("unknown mock binding `{id}`"))?;
    }
    let (width, height) = if compact {
        (80, 24)
    } else {
        (SAMPLE_WIDTH, SAMPLE_HEIGHT)
    };
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend)?;
    terminal.draw(|frame| render(frame, &app))?;
    let buffer = terminal.backend().buffer();
    for y in 0..height {
        let mut line = String::new();
        for x in 0..width {
            line.push_str(buffer[(x, y)].symbol());
        }
        println!("{}", line.trim_end());
    }
    Ok(())
}

struct TerminalGuard {
    bracketed_paste: bool,
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.bracketed_paste {
            let _ = execute!(io::stdout(), DisableBracketedPaste);
        }
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

pub fn run(
    config: &AppConfig,
    start_screen: Screen,
    service: Option<ServiceInfo>,
    notice: Option<String>,
    failure: Option<String>,
    example: Option<ExampleResult>,
    input: &mut Option<TaskInput>,
    comparison_result: Option<Value>,
    selection: &mut Selection,
) -> Result<Option<Action>> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!(
            "TUI needs an interactive terminal; use `decfit tui --snapshot browse` for a mock screen"
        )
    }
    let mut app = App::new(hardware::detect(&config.cache_dir), start_screen);
    app.isolation = config.isolation;
    app.models = catalog::candidates_for(&app.hardware, config.isolation);
    app.live_memory = Some(hardware::memory_snapshot());
    app.input = input.take();
    if let Some(summary) = comparison_result {
        let selected = completed_models(&summary)
            .position(|row| row["id"] == summary["recommended"])
            .unwrap_or(0);
        app.task_view = Some(TaskView::Results { summary, selected });
    }
    app.benchmarks = crate::local_benchmarks(config, &app.hardware);
    app.profile = selection.profile;
    app.task = selection.task;
    app.language = selection.language;
    app.decision_types = selection.decision_types.clone();
    app.device = config.device;
    app.refresh_recommendation(Some(config));
    app.log_path = Some(config.cache_dir.join("decfit-server.log"));
    app.select_saved_model(selection.model.as_deref());
    app.service = service;
    app.example = example;
    if let Some(error) = &failure
        && let Some(log) = error.lines().find_map(|line| line.strip_prefix("Log: "))
    {
        app.log_path = Some(PathBuf::from(log));
    }
    app.failure = failure.or(app.failure);
    if let Some(notice) = notice {
        app.notice = notice;
    }
    enable_raw_mode()?;
    let mut guard = TerminalGuard {
        bracketed_paste: false,
    };
    execute!(io::stdout(), EnterAlternateScreen)?;
    guard.bracketed_paste = execute!(io::stdout(), EnableBracketedPaste).is_ok();
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    while !app.quit && app.action.is_none() {
        terminal.draw(|frame| render(frame, &app))?;
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => app.handle_key(key.code, config),
            Event::Paste(text) => app.handle_paste(&text),
            _ => {}
        }
    }
    *selection = Selection {
        model: app.selected_model().map(|model| model.id.to_owned()),
        profile: app.profile,
        task: app.task,
        language: app.language,
        decision_types: app.decision_types,
    };
    *input = app.input;
    Ok(app.action)
}

pub enum DeploymentResult {
    Success,
    Failure(String),
    Quit,
}

fn finish_event_reader(
    reader: std::thread::JoinHandle<()>,
    stopped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    event_pipe: Option<std::fs::File>,
) -> Result<()> {
    #[cfg(windows)]
    {
        stopped.store(true, std::sync::atomic::Ordering::Release);
        use std::os::windows::io::AsRawHandle;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while !reader.is_finished() && std::time::Instant::now() < deadline {
            // A detached service can retain a copy of the pipe writer. Its
            // lifetime must not control completion of the deployment UI.
            unsafe {
                windows_sys::Win32::System::IO::CancelSynchronousIo(reader.as_raw_handle() as _);
            }
            if let Some(pipe) = &event_pipe {
                unsafe {
                    windows_sys::Win32::System::IO::CancelIoEx(
                        pipe.as_raw_handle() as _,
                        std::ptr::null(),
                    );
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !reader.is_finished() {
            bail!("deployment ended but its event reader did not stop within one second")
        }
    }
    #[cfg(not(windows))]
    let _ = (stopped, event_pipe);
    reader
        .join()
        .map_err(|_| anyhow::anyhow!("deployment event reader failed"))
}

/// The child emits the same events as CLI `up`; terminal ownership stays here.
pub fn deploy(config: &AppConfig) -> Result<DeploymentResult> {
    run_operation(config, None)
}
pub fn compare(
    config: &AppConfig,
    suite: &[u8],
    output: &Path,
    resume: bool,
) -> Result<DeploymentResult> {
    if resume {
        return run_operation(config, Some((&output.join("suite.json"), output, true)));
    }
    // Give the existing comparison command the bytes selected during import.
    // It saves its own frozen suite inside the private job directory.
    let input = output.with_extension("input.json");
    crate::safe_fs::atomic_write(&input, suite)?;
    let result = run_operation(config, Some((&input, output, false)));
    std::fs::remove_file(input).context("removing the temporary comparison input")?;
    result
}
fn run_operation(
    config: &AppConfig,
    comparison: Option<(&std::path::Path, &std::path::Path, bool)>,
) -> Result<DeploymentResult> {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("--cache-dir")
        .arg(&config.cache_dir)
        .arg("--model")
        .arg(&config.model)
        .arg("--device")
        .arg(config.device.as_str())
        .arg("--port")
        .arg(config.port.to_string())
        .arg("--isolation")
        .arg(config.isolation.as_str());
    if config.offline {
        command.arg("--offline");
    }
    if let Some(home) = &config.llama_cpp_home {
        command.arg("--llama-cpp-home").arg(home);
    }
    crate::safe_fs::create_private_dir_all(&config.cache_dir)?;
    let stderr_path = config.cache_dir.join("deployment-launch.log");
    let stderr = crate::safe_fs::open_private_append(&stderr_path)?;
    if let Some((suite, output, resume)) = comparison {
        command
            .arg("compare")
            .arg("--suite")
            .arg(suite)
            .arg("--output-dir")
            .arg(output)
            .arg("--json");
        if resume {
            command.arg("--resume");
        }
    } else {
        command.arg("up");
    }
    command
        .env("DECFIT_PROGRESS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr));
    #[cfg(not(windows))]
    struct ChildGuard(std::process::Child);
    #[cfg(not(windows))]
    impl ChildGuard {
        fn as_child_mut(&mut self) -> &mut std::process::Child {
            &mut self.0
        }
    }
    #[cfg(windows)]
    struct WindowsChildGuard {
        child: std::process::Child,
        group: crate::operation::ProcessGroup,
        cancel: std::path::PathBuf,
    }
    #[cfg(windows)]
    impl Drop for WindowsChildGuard {
        fn drop(&mut self) {
            if self.child.try_wait().ok().flatten().is_none() {
                let _ = std::fs::write(&self.cancel, b"cancel");
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline && self.child.try_wait().ok().flatten().is_none() {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if self.child.try_wait().ok().flatten().is_none() {
                    let _ = self.child.kill();
                }
                let _ = self.child.wait();
            }
            let _ = std::fs::remove_file(&self.cancel);
        }
    }
    #[cfg(windows)]
    impl WindowsChildGuard {
        fn as_child_mut(&mut self) -> &mut std::process::Child {
            &mut self.child
        }
    }
    #[cfg(not(windows))]
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                #[cfg(unix)]
                unsafe {
                    libc::kill(self.0.id() as i32, libc::SIGINT);
                }
                let _ = self.0.wait();
            }
        }
    }
    #[cfg(windows)]
    let mut child = {
        use std::os::windows::process::CommandExt;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce)
            .map_err(|e| anyhow::anyhow!("secure cancellation identity unavailable: {e}"))?;
        let cancel = config
            .cache_dir
            .join(format!(".cancel-{}", hex::encode(nonce)));
        command
            .env("DECFIT_CANCEL_FILE", &cancel)
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let mut process = command.spawn()?;
        let group = match crate::operation::ProcessGroup::new(process.id()) {
            Ok(group) => group,
            Err(error) => {
                let _ = process.kill();
                let _ = process.wait();
                return Err(error);
            }
        };
        WindowsChildGuard {
            child: process,
            group,
            cancel,
        }
    };
    #[cfg(not(windows))]
    let mut child = ChildGuard(command.spawn()?);
    let stdout = child
        .as_child_mut()
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("deployment has no event stream"))?;
    let (send, receive) = std::sync::mpsc::channel();
    #[cfg(windows)]
    let event_pipe = {
        use std::os::windows::io::AsHandle;
        Some(std::fs::File::from(
            stdout.as_handle().try_clone_to_owned()?,
        ))
    };
    #[cfg(not(windows))]
    let event_pipe = None;
    let reader_stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader_stop = reader_stopped.clone();
    let reader = std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            if reader_stop.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            if line.is_err() {
                break;
            }
            if let Ok(line) = line
                && let Ok(event) = serde_json::from_str::<crate::operation::Event>(&line)
            {
                let _ = send.send(event);
            }
        }
    });
    let mut app = App::new(hardware::detect(&config.cache_dir), Screen::Deployment);
    app.comparing = comparison.is_some();
    app.isolation = config.isolation;
    app.models = catalog::candidates_for(&app.hardware, config.isolation);
    app.device = config.device;
    app.selected = app
        .models
        .iter()
        .position(|m| m.id == config.model)
        .unwrap_or(0);
    app.progress = Some(crate::operation::Event {
        stage: "preflight".into(),
        message: "Checking environment".into(),
        asset: None,
        received: None,
        total: None,
        elapsed_ms: 0,
        stage_elapsed_ms: 0,
        stage_durations_ms: Default::default(),
        log_path: stderr_path.clone(),
        outcome: None,
        diagnostic: None,
    });
    app.notice = if comparison.is_some(){"Task comparison: two CPU bindings, serial isolated services. Esc cancels; q cancels and exits."}else{"Deployment in progress. Esc cancels; q cancels and exits."}.into();
    enable_raw_mode()?;
    let _terminal_guard = TerminalGuard {
        bracketed_paste: false,
    };
    execute!(io::stdout(), EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let started = Instant::now();
    let mut cancelling = false;
    let mut quit = false;
    loop {
        if let Some((_, root, _)) = comparison {
            if let Ok(bytes) = std::fs::read(root.join("comparison-job.json")) {
                if let Ok(job) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    if let Some(model) = job["models"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|r| r["status"] == "running")
                        .and_then(|r| r["id"].as_str())
                    {
                        if let Some(index) = app.models.iter().position(|r| r.id == model) {
                            app.selected = index;
                        }
                        if let Some(progress) = &mut app.progress {
                            progress.message = format!("Comparing {model}; raw cases remain local");
                            progress.stage = "task_eval".into();
                        }
                    }
                }
            }
            // Operation logs are JSON lines, with the same phase/bytes fields as deployment.
            let latest = std::fs::read_dir(root.join("cache/logs"))
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .max_by_key(|e| e.metadata().ok().and_then(|m| m.modified().ok()));
            if let Some(log) = latest {
                if let Ok(bytes) = std::fs::read(log.path()) {
                    if let Some(event) = bytes.split(|b| *b == b'\n').rev().find_map(|line| {
                        serde_json::from_slice::<crate::operation::Event>(line).ok()
                    }) {
                        app.progress = Some(event);
                    }
                }
            }
        }
        for event in receive.try_iter() {
            app.progress = Some(event);
        }
        if let Some(progress) = &mut app.progress {
            progress.elapsed_ms = started.elapsed().as_millis() as u64;
        }
        terminal.draw(|frame| render(frame, &app))?;
        if let Some(status) = child.as_child_mut().try_wait()? {
            #[cfg(windows)]
            if status.success() {
                child.group.disarm()?;
            }
            finish_event_reader(reader, reader_stopped, event_pipe)?;
            for event in receive.try_iter() {
                app.progress = Some(event);
            }
            if quit {
                return Ok(DeploymentResult::Quit);
            }
            if status.success() {
                return Ok(DeploymentResult::Success);
            }
            let message = app
                .progress
                .as_ref()
                .filter(|e| e.outcome.is_some())
                .map(operation_failure_message)
                .unwrap_or_else(|| {
                    format!(
                        "Stage: preflight\n{}\nLog: {}",
                        log_tail(&stderr_path, 5),
                        stderr_path.display()
                    )
                });
            return Ok(DeploymentResult::Failure(message));
        }
        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    quit |= key.code == KeyCode::Char('q');
                    if !cancelling {
                        cancelling = true;
                        #[cfg(unix)]
                        unsafe {
                            libc::kill(child.0.id() as i32, libc::SIGINT);
                        }
                        #[cfg(windows)]
                        std::fs::write(&child.cancel, b"cancel")?;
                        app.notice = "Cancelling; waiting for owned processes and startup state to be cleaned.".into();
                    }
                }
                KeyCode::Char('l') => app.show_logs = !app.show_logs,
                _ => {}
            }
        }
    }
}

fn operation_failure_message(event: &crate::operation::Event) -> String {
    let recovery = event.diagnostic.as_ref().map_or_else(
        || event.message.clone(),
        |diagnostic| {
            format!(
                "Code: {}\nNext: {}\n{}",
                diagnostic.code, diagnostic.next_action, event.message
            )
        },
    );
    format!(
        "Stage: {}\n{recovery}\nLog: {}",
        event.stage,
        event.log_path.display()
    )
}
