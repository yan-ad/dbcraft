use crate::{theme::*, ui::*};
use dbcraft::{
    db::{self, DataSource, Kind, ObjectKind, Outcome, QueryResult, Ssl, TableInfo},
    store::{self, Settings},
};
use gpui_kit::{
    assets::IconName,
    component::tooltip::Tooltip,
    component::{
        Icon,
        input::{Editor, EditorState, Input, InputEvent, InputState},
    },
    prelude::*,
    *,
};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

actions!(
    dbcraft,
    [
        RunQuery,
        NewConsole,
        CloseTab,
        ToggleExplorer,
        SearchEverywhere,
        OpenSettings,
        RefreshSelected,
        OpenProperties,
        Cancel,
        Quit
    ]
);

const TITLE_BAR_HEIGHT: f32 = 40.;
pub const HELP_URL: &str = "https://www.sqlite.org/lang.html";

// ---- model ------------------------------------------------------------------

#[derive(Clone)]
pub enum Act {
    NewDataSource,
    NewDataSourceOf(Kind),
    EditDataSource(u64),
    RemoveDataSource(u64),
    ConfirmRemove(u64),
    RefreshSource(u64),
    RefreshAll,
    ToggleActive(u64),
    LocateActive,
    ExpandAll,
    CollapseAll,
    RenameObject(u64, String),
    PickSchemas(u64),
    DropObject(u64, String),
    ConfirmDrop(u64, String),
    CopyDdl(u64, String),
    RefreshSelected,
    OpenProperties,
    RevealSource(u64),
    NewConsole(Option<u64>),
    OpenTable(u64, String),
    OpenDdl(u64, String),
    CopyText(String),
    CopyCell(usize, usize),
    CopyRow(usize, bool),
    GotoTab(usize),
    CloseTab(usize),
    CloseOthers(usize),
    CloseAll,
    OpenSettings,
    OpenKeymap,
    OpenSearch,
    OpenNotifications,
    ToggleExplorer,
    ToggleResults,
    ToggleFiles,
    ResetLayout,
    ToggleColumnTypes,
    ToggleSystemTables,
    SetTabSource(u64),
    SetTxManual(bool),
    Commit,
    Rollback,
    ExportCsv,
    CopyCsv,
    GitInit,
    GitCommit,
    RevealProject,
    OpenHelp,
    ClearNotes,
    Quit,
}

#[derive(Clone)]
pub struct MenuItem {
    pub label: SharedString,
    pub act: Option<Act>,
    pub shortcut: &'static str,
    pub checked: Option<bool>,
    pub icon: Option<IconName>,
    pub engine: Option<Kind>,
    pub separator: bool,
    pub children: Vec<MenuItem>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>, act: Act) -> Self {
        Self {
            label: label.into(),
            act: Some(act),
            shortcut: "",
            checked: None,
            icon: None,
            engine: None,
            separator: false,
            children: Vec::new(),
        }
    }
    pub fn header(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            act: None,
            shortcut: "",
            checked: None,
            icon: None,
            engine: None,
            separator: false,
            children: Vec::new(),
        }
    }
    pub fn sub(label: impl Into<SharedString>, children: Vec<MenuItem>) -> Self {
        Self {
            children,
            ..Self::header(label)
        }
    }
    pub fn sep() -> Self {
        Self {
            separator: true,
            ..Self::header("")
        }
    }
    pub fn checked(mut self, value: bool) -> Self {
        self.checked = Some(value);
        self
    }
    pub fn key(mut self, shortcut: &'static str) -> Self {
        self.shortcut = shortcut;
        self
    }
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
}

pub struct Menu {
    pub pos: Point<Pixels>,
    pub items: Vec<MenuItem>,
    pub open_sub: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DsTab {
    General,
    Options,
    Ssh,
    Schemas,
    Advanced,
}

pub struct DsForm {
    pub editing: Option<u64>,
    pub kind: Kind,
    pub tab: DsTab,
    pub name: Entity<InputState>,
    pub host: Entity<InputState>,
    pub port: Entity<InputState>,
    pub user: Entity<InputState>,
    pub password: Entity<InputState>,
    pub database: Entity<InputState>,
    pub url: Entity<InputState>,
    pub path: Entity<InputState>,
    pub socket: Entity<InputState>,
    pub ssh_host: Entity<InputState>,
    pub ssh_port: Entity<InputState>,
    pub ssh_user: Entity<InputState>,
    pub ssh_key: Entity<InputState>,
    pub ssh_secret: Entity<InputState>,
    pub ca_file: Entity<InputState>,
    pub client_cert: Entity<InputState>,
    pub client_key: Entity<InputState>,
    pub time_zone: Entity<InputState>,
    pub startup: Entity<InputState>,
    pub object_filter: Entity<InputState>,
    pub schema_search: Entity<InputState>,
    pub props: Vec<(&'static str, Entity<InputState>)>,
    pub conn_type: db::ConnType,
    pub auth: db::Auth,
    pub save_password: db::SavePassword,
    pub ssl: Ssl,
    pub ssh_enabled: bool,
    pub ssh_auth: db::SshAuth,
    pub read_only: bool,
    pub manual_tx: bool,
    pub all_schemas: bool,
    pub schemas: Vec<String>,
    /// Every schema the server offers, once loaded from the Schemas tab.
    pub schema_list: Option<Vec<String>>,
    pub schema_error: Option<String>,
    pub schema_loading: bool,
    pub testing: bool,
    pub test: Option<Result<String, String>>,
}

pub struct SchemaPicker {
    pub source: u64,
    /// `None` while the list is loading.
    pub all: Option<Vec<String>>,
    pub error: Option<String>,
    pub selected: HashSet<String>,
}

pub struct SearchState {
    pub input: Entity<InputState>,
    pub selected: usize,
}

#[allow(clippy::large_enum_variant)]
pub enum Modal {
    DataSource(DsForm),
    Search(SearchState),
    Settings,
    Keymap,
    Notifications,
    Confirm {
        message: String,
        confirm_label: &'static str,
        act: Act,
    },
    Schemas(SchemaPicker),
    Rename {
        source: u64,
        old: String,
        input: Entity<InputState>,
    },
}

pub struct Note {
    pub text: String,
    pub error: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TabKind {
    Console,
    Table,
    Ddl,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ResultView {
    Output,
    Grid,
}

pub struct LogLine {
    pub ok: bool,
    pub sql: String,
    pub message: String,
}

/// State of the DataGrip-style table editor of a table tab (SQL engines only).
pub struct TableData {
    pub table: String,
    pub filter: Entity<InputState>,
    pub order: Entity<InputState>,
    pub cell: Entity<InputState>,
    pub page: usize,
    /// Edited cells by (row, column); rows past the loaded ones are `added`.
    pub edits: BTreeMap<(usize, usize), String>,
    pub deleted: BTreeSet<usize>,
    pub added: Vec<Vec<String>>,
    pub editing: Option<(usize, usize)>,
    pub error: Option<String>,
}

pub struct QueryTab {
    pub data: Option<TableData>,
    pub id: usize,
    pub title: String,
    pub kind: TabKind,
    pub source: u64,
    pub editor: Entity<EditorState>,
    pub result: Option<QueryResult>,
    pub log: Vec<LogLine>,
    pub view: ResultView,
    pub selected_row: Option<usize>,
    pub sort: Option<(usize, bool)>,
    pub running: bool,
    pub run_when_ready: bool,
    pub manual_tx: bool,
    pub in_tx: bool,
}

impl QueryTab {
    pub fn file_name(&self) -> String {
        match self.kind {
            TabKind::Console => format!("{}.sql", self.title),
            _ => self.title.clone(),
        }
    }

    /// Row indexes in display order (applies the header sort).
    pub fn order(&self) -> Vec<usize> {
        let Some(result) = &self.result else {
            return Vec::new();
        };
        let mut order: Vec<usize> = (0..result.rows.len()).collect();
        if let Some((column, ascending)) = self.sort {
            order.sort_by(|&a, &b| {
                let (x, y) = (&result.rows[a][column], &result.rows[b][column]);
                let ordering = match (x == "NULL", y == "NULL") {
                    (true, true) => Ordering::Equal,
                    (true, false) => return Ordering::Greater,
                    (false, true) => return Ordering::Less,
                    _ => match (x.parse::<f64>(), y.parse::<f64>()) {
                        (Ok(x), Ok(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
                        _ => x.to_lowercase().cmp(&y.to_lowercase()),
                    },
                };
                if ascending {
                    ordering
                } else {
                    ordering.reverse()
                }
            });
        }
        order
    }
}

pub enum Load {
    Inactive,
    Loading,
    Ready,
    Failed(String),
}

pub struct Source {
    pub cfg: DataSource,
    pub conn: Option<Arc<Mutex<db::Conn>>>,
    pub schema: Vec<TableInfo>,
    pub load: Load,
    generation: u64,
}

pub struct Workspace {
    pub tabs: Vec<QueryTab>,
    pub active: usize,
    next_tab_id: usize,
    console_count: usize,
    pub sources: Vec<Source>,
    pub settings: Settings,
    pub project: PathBuf,
    pub git_branch: Option<String>,
    pub expanded: HashSet<String>,
    pub auto_expanded: HashSet<u64>,
    pub selected_node: Option<String>,
    pub selected_source: Option<u64>,
    pub selected_table: Option<(u64, String)>,
    pub show_explorer: bool,
    pub show_files: bool,
    pub show_results: bool,
    pub scratches_open: bool,
    pub project_open: bool,
    pub copied: bool,
    pub menu: Option<Menu>,
    pub modal: Option<Modal>,
    pub notes: Vec<Note>,
    pub unread: bool,
    pub toast: Option<(usize, String, bool)>,
    toast_seq: usize,
    pub next_source_id: u64,
    pub focus: FocusHandle,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let project = store::project_dir();
        let settings = store::load_settings(&project);
        let configs = store::load_sources(&project);
        let _ = store::save_sources(&project, &configs);
        let _ = store::save_settings(&project, &settings);
        let next_source_id = configs.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let expanded = configs.iter().map(|c| format!("ds:{}", c.id)).collect();
        let sources = configs
            .into_iter()
            .map(|cfg| Source {
                cfg,
                conn: None,
                schema: Vec::new(),
                load: Load::Loading,
                generation: 0,
            })
            .collect::<Vec<_>>();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut workspace = Self {
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 0,
            console_count: 0,
            git_branch: store::git::branch(&project),
            sources,
            settings,
            project,
            expanded,
            auto_expanded: HashSet::new(),
            selected_node: None,
            selected_source: None,
            selected_table: None,
            show_explorer: true,
            show_files: true,
            show_results: true,
            scratches_open: true,
            project_open: true,
            copied: false,
            menu: None,
            modal: None,
            notes: Vec::new(),
            unread: false,
            toast: None,
            toast_seq: 0,
            next_source_id,
            focus,
        };
        set_editor_font_size(workspace.settings.font_size, cx);
        let ids: Vec<u64> = workspace.sources.iter().map(|s| s.cfg.id).collect();
        for id in ids {
            workspace.connect(id, cx);
        }
        if let Some(demo) = workspace
            .sources
            .iter()
            .find(|s| s.cfg.path.is_none())
            .map(|s| s.cfg.id)
        {
            workspace.new_console(Some(demo), Some(db::DEFAULT_SQL), window, cx);
        }
        workspace
    }

    // ---- data sources ---------------------------------------------------------

    pub fn source(&self, id: u64) -> Option<&Source> {
        self.sources.iter().find(|s| s.cfg.id == id)
    }

    pub fn current_source(&self) -> Option<u64> {
        self.selected_source
            .filter(|id| self.source(*id).is_some())
            .or_else(|| {
                self.tabs
                    .get(self.active)
                    .map(|t| t.source)
                    .filter(|id| self.source(*id).is_some())
            })
            .or_else(|| self.sources.first().map(|s| s.cfg.id))
    }

    pub fn save_sources(&mut self, cx: &mut Context<Self>) {
        let configs: Vec<DataSource> = self.sources.iter().map(|s| s.cfg.clone()).collect();
        if let Err(error) = store::save_sources(&self.project, &configs) {
            self.notify(format!("Could not save data sources: {error}"), true, cx);
        }
    }

    pub fn save_settings(&mut self, cx: &mut Context<Self>) {
        set_editor_font_size(self.settings.font_size, cx);
        if let Err(error) = store::save_settings(&self.project, &self.settings) {
            self.notify(format!("Could not save settings: {error}"), true, cx);
        }
        cx.notify();
    }

    /// (Re)connects a data source in the background and reads its schema.
    pub fn connect(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(source) = self.sources.iter_mut().find(|s| s.cfg.id == id) else {
            return;
        };
        source.generation += 1;
        source.load = Load::Loading;
        source.conn = None;
        source.schema.clear();
        let (cfg, generation) = (source.cfg.clone(), source.generation);
        let task = cx.background_executor().spawn(async move {
            let mut connection = db::open(&cfg)?;
            let schema = db::schema(&mut connection, &cfg)?;
            Ok::<_, String>((connection, schema))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(source) = this.sources.iter_mut().find(|s| s.cfg.id == id) else {
                    return;
                };
                if source.generation != generation {
                    return;
                }
                let name = source.cfg.name.clone();
                let mut failure = None;
                match result {
                    Ok((connection, schema)) => {
                        source.conn = Some(Arc::new(Mutex::new(connection)));
                        source.schema = schema;
                        source.load = Load::Ready;
                        if this.auto_expanded.insert(id) {
                            this.expand_source_defaults(id);
                        }
                    }
                    Err(error) => {
                        source.load = Load::Failed(error.clone());
                        failure = Some(error);
                    }
                }
                if let Some(error) = failure {
                    this.notify(format!("Cannot connect to \"{name}\": {error}"), true, cx);
                }
                let waiting: Vec<usize> = this
                    .tabs
                    .iter()
                    .filter(|t| t.source == id && t.run_when_ready)
                    .map(|t| t.id)
                    .collect();
                for tab in waiting {
                    this.run_tab(tab, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-reads the schema over the open connection, or reconnects when there is none.
    pub fn refresh_source(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(connection) = self.source(id).and_then(|s| s.conn.clone()) else {
            self.connect(id, cx);
            return;
        };
        let Some(cfg) = self.source(id).map(|s| s.cfg.clone()) else {
            return;
        };
        let task = cx.background_executor().spawn(async move {
            let mut guard = connection.lock().unwrap_or_else(|e| e.into_inner());
            db::schema(&mut guard, &cfg)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut failure = None;
                if let Some(source) = this.sources.iter_mut().find(|s| s.cfg.id == id) {
                    match result {
                        Ok(schema) => source.schema = schema,
                        Err(error) => failure = Some(error),
                    }
                }
                if let Some(error) = failure {
                    this.notify(format!("Refresh failed: {error}"), true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn add_source(&mut self, cfg: DataSource, cx: &mut Context<Self>) {
        let id = cfg.id;
        self.sources.push(Source {
            cfg,
            conn: None,
            schema: Vec::new(),
            load: Load::Loading,
            generation: 0,
        });
        self.expanded.insert(format!("ds:{id}"));
        self.save_sources(cx);
        self.connect(id, cx);
    }

    pub fn remove_source(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(position) = self.sources.iter().position(|s| s.cfg.id == id) else {
            return;
        };
        let removed = self.sources.remove(position);
        self.tabs.retain(|t| t.source != id);
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        if self.selected_source == Some(id) {
            self.selected_source = None;
            self.selected_node = None;
        }
        if self.selected_table.as_ref().is_some_and(|(s, _)| *s == id) {
            self.selected_table = None;
        }
        self.save_sources(cx);
        self.notify(
            format!("Data source \"{}\" removed", removed.cfg.name),
            false,
            cx,
        );
    }

    // ---- notifications --------------------------------------------------------

    pub fn notify(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        let text = text.into();
        self.notes.push(Note {
            text: text.clone(),
            error,
        });
        self.unread = true;
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.toast = Some((seq, text, error));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|t| t.0 == seq) {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ---- tabs -------------------------------------------------------------------

    fn push_tab(
        &mut self,
        title: String,
        kind: TabKind,
        source: u64,
        sql: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let sql = sql.to_owned();
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .default_value(sql)
        });
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(QueryTab {
            data: None,
            id,
            title,
            kind,
            source,
            editor,
            result: None,
            log: Vec::new(),
            view: ResultView::Grid,
            selected_row: None,
            sort: None,
            running: false,
            run_when_ready: false,
            manual_tx: self.source(source).is_some_and(|s| s.cfg.manual_tx),
            in_tx: false,
        });
        self.active = self.tabs.len() - 1;
        self.copied = false;
        cx.notify();
        id
    }

    pub fn new_console(
        &mut self,
        source: Option<u64>,
        sql: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = source.or_else(|| self.current_source()) else {
            self.open_ds_form(None, Kind::Postgres, window, cx);
            return;
        };
        self.console_count += 1;
        let title = match self.console_count {
            1 => "console".to_owned(),
            n => format!("console_{}", n - 1),
        };
        let run = sql.is_some();
        let kind = self.source_kind(source);
        let id = self.push_tab(
            title,
            TabKind::Console,
            source,
            sql.unwrap_or(kind.console_hint()),
            window,
            cx,
        );
        if run {
            self.run_tab(id, cx);
        }
    }

    pub fn open_table(
        &mut self,
        source: u64,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.kind == TabKind::Table && t.title == name && t.source == source)
        {
            self.activate(index, cx);
            return;
        }
        let kind = self.source_kind(source);
        let id = self.push_tab(
            name.to_owned(),
            TabKind::Table,
            source,
            &kind.browse(name, self.settings.row_limit + 1),
            window,
            cx,
        );
        if kind.is_sql() {
            let make = |window: &mut Window, cx: &mut Context<Self>, hint: &str, commit: bool| {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint.to_owned()));
                cx.subscribe_in(
                    &input,
                    window,
                    move |this, _, event: &InputEvent, window, cx| {
                        if let InputEvent::PressEnter { .. } = event {
                            if commit {
                                this.commit_cell(id, cx);
                            } else {
                                this.reload_table(id, true, cx);
                            }
                            let _ = window;
                        }
                    },
                )
                .detach();
                input
            };
            let data = TableData {
                table: name.to_owned(),
                filter: make(window, cx, "WHERE  e.g. id > 10 AND plan = 'pro'", false),
                order: make(window, cx, "ORDER BY  e.g. created_at DESC", false),
                cell: make(window, cx, "", true),
                page: 0,
                edits: BTreeMap::new(),
                deleted: BTreeSet::new(),
                added: Vec::new(),
                editing: None,
                error: None,
            };
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                tab.data = Some(data);
            }
        }
        self.run_tab(id, cx);
    }

    /// The SELECT behind a table tab: filter, order and page applied.
    fn table_sql(&self, tab: &QueryTab, cx: &App) -> Option<String> {
        let data = tab.data.as_ref()?;
        let kind = self.source_kind(tab.source);
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let (filter, order) = (value(&data.filter), value(&data.order));
        let limit = self.settings.row_limit;
        let mut sql = format!("SELECT *\nFROM {}", kind.quote_path(&data.table));
        if !filter.is_empty() {
            let filter = filter
                .trim_start_matches("WHERE ")
                .trim_start_matches("where ");
            sql.push_str(&format!("\nWHERE {filter}"));
        }
        if !order.is_empty() {
            let order = order
                .trim_start_matches("ORDER BY ")
                .trim_start_matches("order by ");
            sql.push_str(&format!("\nORDER BY {order}"));
        }
        sql.push_str(&format!(
            "\nLIMIT {} OFFSET {}",
            limit + 1,
            data.page * limit
        ));
        Some(sql)
    }

    /// Runs the table query again (optionally from the first page), dropping pending edits.
    pub fn reload_table(&mut self, id: usize, first_page: bool, cx: &mut Context<Self>) {
        if let Some(data) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == id)
            .and_then(|t| t.data.as_mut())
        {
            if first_page {
                data.page = 0;
            }
            data.edits.clear();
            data.deleted.clear();
            data.added.clear();
            data.editing = None;
        }
        self.run_tab(id, cx);
    }

    fn active_data(&mut self) -> Option<(&mut QueryTab, usize)> {
        let tab = self.tabs.get_mut(self.active)?;
        tab.data.as_ref()?;
        let id = tab.id;
        Some((tab, id))
    }

    /// Current value of a cell: the pending edit, else what was loaded.
    fn cell_value(tab: &QueryTab, row: usize, column: usize) -> String {
        let Some(data) = &tab.data else {
            return String::new();
        };
        if let Some(value) = data.edits.get(&(row, column)) {
            return value.clone();
        }
        let loaded = tab.result.as_ref().map_or(0, |r| r.rows.len());
        if row < loaded {
            tab.result
                .as_ref()
                .map(|r| r.rows[row][column].clone())
                .unwrap_or_default()
        } else {
            data.added
                .get(row - loaded)
                .and_then(|r| r.get(column))
                .cloned()
                .unwrap_or_default()
        }
    }

    pub fn start_edit(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read_only = self
            .tabs
            .get(self.active)
            .and_then(|t| self.source(t.source))
            .is_some_and(|s| s.cfg.read_only);
        if read_only {
            self.notify("This data source is read-only.", true, cx);
            return;
        }
        if let Some((tab, id)) = self.active_data() {
            let value = Self::cell_value(tab, row, column);
            let value = if value == "NULL" {
                String::new()
            } else {
                value
            };
            let Some(data) = tab.data.as_mut() else {
                return;
            };
            let cell = data.cell.clone();
            let previous = data.editing.replace((row, column));
            let _ = previous;
            cell.update(cx, |input, cx| input.set_value(value, window, cx));
            cell.read(cx).focus_handle(cx).focus(window, cx);
            let _ = id;
        }
        cx.notify();
    }

    pub fn commit_cell(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let loaded = tab.result.as_ref().map_or(0, |r| r.rows.len());
        let Some(data) = tab.data.as_mut() else {
            return;
        };
        let Some((row, column)) = data.editing.take() else {
            return;
        };
        let text = data.cell.read(cx).value().to_string();
        if row >= loaded {
            if let Some(cell) = data
                .added
                .get_mut(row - loaded)
                .and_then(|r| r.get_mut(column))
            {
                *cell = text;
            }
        } else {
            let original = tab
                .result
                .as_ref()
                .map(|r| r.rows[row][column].clone())
                .unwrap_or_default();
            let data = tab.data.as_mut().unwrap();
            if text == original || (original == "NULL" && text.is_empty()) {
                data.edits.remove(&(row, column));
            } else {
                data.edits.insert((row, column), text);
            }
        }
        cx.notify();
    }

    pub fn cancel_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((tab, _)) = self.active_data() else {
            return false;
        };
        let editing = tab.data.as_mut().and_then(|d| d.editing.take()).is_some();
        if editing {
            cx.notify();
        }
        editing
    }

    pub fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, _)) = self.active_data() else {
            return;
        };
        let Some(columns) = tab.result.as_ref().map(|r| r.columns.len()) else {
            return;
        };
        let loaded = tab.result.as_ref().map_or(0, |r| r.rows.len());
        let Some(data) = tab.data.as_mut() else {
            return;
        };
        data.added.push(vec![String::new(); columns]);
        let row = loaded + data.added.len() - 1;
        tab.selected_row = Some(row);
        self.start_edit(row, 0, window, cx);
    }

    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some((tab, _)) = self.active_data() else {
            return;
        };
        let Some(row) = tab.selected_row else { return };
        let loaded = tab.result.as_ref().map_or(0, |r| r.rows.len());
        let Some(data) = tab.data.as_mut() else {
            return;
        };
        if row >= loaded {
            data.added.remove(row - loaded);
            tab.selected_row = None;
        } else if !data.deleted.remove(&row) {
            data.deleted.insert(row);
        }
        cx.notify();
    }

    pub fn revert_edits(&mut self, cx: &mut Context<Self>) {
        if let Some((_, id)) = self.active_data() {
            if let Some(data) = self
                .tabs
                .iter_mut()
                .find(|t| t.id == id)
                .and_then(|t| t.data.as_mut())
            {
                data.edits.clear();
                data.deleted.clear();
                data.added.clear();
                data.editing = None;
            }
            cx.notify();
        }
    }

    /// Turns the pending changes into UPDATE / INSERT / DELETE statements keyed by the
    /// primary key.
    fn change_statements(&self, tab: &QueryTab) -> Result<Vec<String>, String> {
        let data = tab.data.as_ref().ok_or("Not a table tab.")?;
        let result = tab.result.as_ref().ok_or("Nothing is loaded.")?;
        let kind = self.source_kind(tab.source);
        let info = self
            .source(tab.source)
            .and_then(|s| s.schema.iter().find(|t| t.name == data.table))
            .ok_or("The table is not in the introspected schema; refresh the data source.")?;
        let key_columns: Vec<usize> = result
            .columns
            .iter()
            .enumerate()
            .filter(|(_, name)| {
                info.columns
                    .iter()
                    .any(|c| c.primary_key && &c.name == *name)
            })
            .map(|(i, _)| i)
            .collect();
        let table = kind.quote_path(&data.table);
        let literal = |value: &str| {
            if value == "NULL" {
                "NULL".to_owned()
            } else {
                format!("'{}'", value.replace('\'', "''"))
            }
        };
        let locate = |row: usize| -> Result<String, String> {
            if key_columns.is_empty() {
                return Err(
                    "This table has no primary key, so rows cannot be updated or deleted safely."
                        .into(),
                );
            }
            Ok(key_columns
                .iter()
                .map(|&c| {
                    let value = &result.rows[row][c];
                    if value == "NULL" {
                        format!("{} IS NULL", kind.quote(&result.columns[c]))
                    } else {
                        format!("{} = {}", kind.quote(&result.columns[c]), literal(value))
                    }
                })
                .collect::<Vec<_>>()
                .join(" AND "))
        };
        let mut statements = Vec::new();
        let mut by_row: BTreeMap<usize, Vec<(usize, &String)>> = BTreeMap::new();
        for ((row, column), value) in &data.edits {
            if !data.deleted.contains(row) {
                by_row.entry(*row).or_default().push((*column, value));
            }
        }
        for (row, changes) in by_row {
            let sets = changes
                .iter()
                .map(|(c, v)| format!("{} = {}", kind.quote(&result.columns[*c]), literal(v)))
                .collect::<Vec<_>>()
                .join(", ");
            statements.push(format!("UPDATE {table} SET {sets} WHERE {}", locate(row)?));
        }
        for row in &data.deleted {
            statements.push(format!("DELETE FROM {table} WHERE {}", locate(*row)?));
        }
        for row in &data.added {
            let given: Vec<(usize, &String)> = row
                .iter()
                .enumerate()
                .filter(|(_, v)| !v.is_empty())
                .collect();
            if given.is_empty() {
                statements.push(match kind {
                    Kind::MySql | Kind::MariaDb => format!("INSERT INTO {table} () VALUES ()"),
                    _ => format!("INSERT INTO {table} DEFAULT VALUES"),
                });
            } else {
                let names = given
                    .iter()
                    .map(|(c, _)| kind.quote(&result.columns[*c]))
                    .collect::<Vec<_>>()
                    .join(", ");
                let values = given
                    .iter()
                    .map(|(_, v)| literal(v))
                    .collect::<Vec<_>>()
                    .join(", ");
                statements.push(format!("INSERT INTO {table} ({names}) VALUES ({values})"));
            }
        }
        Ok(statements)
    }

    pub fn submit_edits(&mut self, cx: &mut Context<Self>) {
        self.commit_active_cell(cx);
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let (id, source) = (tab.id, tab.source);
        let statements = match self.change_statements(tab) {
            Ok(s) if s.is_empty() => return,
            Ok(s) => s,
            Err(error) => {
                if let Some(data) = self.tabs.get_mut(self.active).and_then(|t| t.data.as_mut()) {
                    data.error = Some(error);
                }
                cx.notify();
                return;
            }
        };
        let Some(conn) = self.source(source).and_then(|s| s.conn.clone()) else {
            self.notify("This data source is not connected.", true, cx);
            return;
        };
        let manual = tab.manual_tx;
        let limits = self.settings.limits();
        let total = statements.len();
        let task = cx.background_executor().spawn(async move {
            let mut guard = conn.lock().unwrap_or_else(|e| e.into_inner());
            for (index, sql) in statements.iter().enumerate() {
                if let Err(error) = db::run(&mut guard, sql, limits, manual) {
                    return Err((index, format!("{error}\nStatement: {sql}")));
                }
            }
            Ok(())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.notify(format!("{total} change{} submitted", if total == 1 { "" } else { "s" }), false, cx);
                    this.reload_table(id, false, cx);
                }
                Err((applied, message)) => {
                    if let Some(data) = this.tabs.iter_mut().find(|t| t.id == id).and_then(|t| t.data.as_mut()) {
                        data.error = Some(format!(
                            "{applied} of {total} changes were applied before this failed (reload to see the table): {message}"
                        ));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn commit_active_cell(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.get(self.active).map(|t| t.id) {
            self.commit_cell(id, cx);
        }
    }

    pub fn change_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let id = tab.id;
        let Some(data) = tab.data.as_mut() else {
            return;
        };
        data.page = data.page.saturating_add_signed(delta);
        self.reload_table(id, false, cx);
    }

    pub fn open_ddl(
        &mut self,
        source: u64,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = format!("{name} [DDL]");
        if let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.title == title && t.source == source)
        {
            self.activate(index, cx);
            return;
        }
        let Some(ddl) = self
            .source(source)
            .and_then(|s| s.schema.iter().find(|t| t.name == name))
            .map(|t| t.ddl.clone())
        else {
            return;
        };
        self.push_tab(title, TabKind::Ddl, source, &ddl, window, cx);
    }

    pub fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        self.active = index;
        self.copied = false;
        cx.notify();
    }

    pub fn close_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        self.tabs.remove(index);
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.copied = false;
        cx.notify();
    }

    pub fn run_active(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.get(self.active).map(|t| t.id) {
            self.run_tab(id, cx);
        }
    }

    pub fn run_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let (source_id, kind, running) = (
            self.tabs[index].source,
            self.tabs[index].kind,
            self.tabs[index].running,
        );
        if running || kind == TabKind::Ddl {
            return;
        }
        let state = self
            .source(source_id)
            .map(|s| (s.conn.clone(), matches!(s.load, Load::Loading)));
        let conn = match state {
            None => return,
            Some((Some(conn), _)) => conn,
            Some((None, true)) => {
                self.tabs[index].run_when_ready = true;
                return;
            }
            Some((None, false)) => {
                self.notify(
                    "This data source is not connected. Refresh it in the Database Explorer.",
                    true,
                    cx,
                );
                return;
            }
        };
        let limits = self.settings.limits();
        let table_sql = self.table_sql(&self.tabs[index], cx);
        let tab = &mut self.tabs[index];
        let selection = tab.editor.read(cx).selected_value().to_string();
        let sql = if let Some(sql) = table_sql {
            sql
        } else if selection.trim().is_empty() {
            tab.editor.read(cx).value().to_string()
        } else {
            selection
        };
        let manual = tab.manual_tx;
        tab.running = true;
        tab.run_when_ready = false;
        tab.selected_row = None;
        self.show_results = true;
        self.copied = false;
        cx.notify();
        let task = {
            let sql = sql.clone();
            cx.background_executor().spawn(async move {
                let mut guard = conn.lock().unwrap_or_else(|e| e.into_inner());
                let result = db::run(&mut guard, &sql, limits, manual);
                (result, db::in_transaction(&mut guard))
            })
        };
        cx.spawn(async move |this, cx| {
            let (result, in_tx) = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut changed_schema = false;
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) {
                    tab.running = false;
                    tab.in_tx = in_tx;
                    let first_line = sql.trim().lines().next().unwrap_or_default().to_owned();
                    match result {
                        Ok(Outcome::Rows(result)) => {
                            tab.log.push(LogLine {
                                ok: true,
                                sql: first_line,
                                message: format!(
                                    "{} row{} retrieved starting from 1 in {:.0} ms{}",
                                    result.rows.len(),
                                    if result.rows.len() == 1 { "" } else { "s" },
                                    (result.elapsed.as_secs_f64() * 1000.).max(1.),
                                    if result.truncated {
                                        " (limited by the row limit in Settings)"
                                    } else {
                                        ""
                                    },
                                ),
                            });
                            tab.result = Some(result);
                            tab.sort = None;
                            tab.view = ResultView::Grid;
                            if let Some(data) = tab.data.as_mut() {
                                data.error = None;
                            }
                        }
                        Ok(Outcome::Done { message, elapsed }) => {
                            tab.log.push(LogLine {
                                ok: true,
                                sql: first_line,
                                message: format!(
                                    "{message} in {:.0} ms",
                                    (elapsed.as_secs_f64() * 1000.).max(1.)
                                ),
                            });
                            tab.view = ResultView::Output;
                            changed_schema = true;
                        }
                        Err(error) => {
                            if let Some(data) = tab.data.as_mut() {
                                data.error = Some(error.clone());
                            }
                            tab.log.push(LogLine {
                                ok: false,
                                sql: first_line,
                                message: error,
                            });
                            tab.view = ResultView::Output;
                        }
                    }
                }
                if changed_schema {
                    this.refresh_source(source_id, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn finish_tx(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let (id, source) = (tab.id, tab.source);
        let Some(conn) = self.source(source).and_then(|s| s.conn.clone()) else {
            return;
        };
        let task = cx.background_executor().spawn(async move {
            let mut guard = conn.lock().unwrap_or_else(|e| e.into_inner());
            let result = db::finish_transaction(&mut guard, commit);
            (result, db::in_transaction(&mut guard))
        });
        cx.spawn(async move |this, cx| {
            let (result, in_tx) = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) {
                    tab.in_tx = in_tx;
                }
                match result {
                    Ok(()) => this.notify(
                        if commit {
                            "Transaction committed"
                        } else {
                            "Transaction rolled back"
                        },
                        false,
                        cx,
                    ),
                    Err(error) => this.notify(format!("Transaction failed: {error}"), true, cx),
                }
                this.refresh_source(source, cx);
            });
        })
        .detach();
    }

    /// Opens the schema folders a user would expect to see first (all of them when there are
    /// at most two, otherwise only the first).
    pub fn expand_source_defaults(&mut self, id: u64) {
        let Some(source) = self.source(id) else {
            return;
        };
        let mut schemas: Vec<String> = Vec::new();
        for table in source.schema.iter().filter(|t| !t.system) {
            if !schemas.contains(&table.schema) {
                schemas.push(table.schema.clone());
            }
        }
        schemas.truncate(if schemas.len() <= 2 { 2 } else { 1 });
        for schema in schemas {
            let keys = schema_keys(id, &schema);
            self.expanded.insert(keys[0].clone());
            self.expanded.insert(keys[1].clone());
        }
    }

    pub fn disconnect(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(source) = self.sources.iter_mut().find(|s| s.cfg.id == id) else {
            return;
        };
        source.generation += 1;
        source.conn = None;
        source.schema.clear();
        source.load = Load::Inactive;
        dbcraft::net::close_tunnel(id);
        let name = source.cfg.name.clone();
        for tab in self.tabs.iter_mut().filter(|t| t.source == id) {
            tab.in_tx = false;
        }
        self.notify(format!("Data source \"{name}\" deactivated"), false, cx);
    }

    /// Namespace shown next to the data source of a tab: the table's schema, else the default one.
    pub fn tab_schema(&self, tab: &QueryTab) -> String {
        let Some(source) = self.source(tab.source) else {
            return String::new();
        };
        if let Some(table) = source
            .schema
            .iter()
            .find(|t| t.name == tab.title.trim_end_matches(" [DDL]"))
        {
            return table.schema.clone();
        }
        match source.cfg.kind {
            Kind::Sqlite => "main".into(),
            Kind::Redis => {
                let db = source.cfg.database.trim_start_matches("db");
                format!("db{}", if db.is_empty() { "0" } else { db })
            }
            _ if !source.cfg.database.is_empty() => source.cfg.database.clone(),
            _ => source
                .cfg
                .schemas
                .first()
                .cloned()
                .or_else(|| source.schema.first().map(|t| t.schema.clone()))
                .unwrap_or_default(),
        }
    }

    pub fn source_kind(&self, id: u64) -> Kind {
        self.source(id).map_or(Kind::Sqlite, |s| s.cfg.kind)
    }

    pub fn object_kind_word(&self, source: u64, name: &str) -> &'static str {
        match self.source_kind(source) {
            Kind::Mongo => return "collection",
            Kind::Redis => return "key",
            _ => {}
        }
        match self
            .source(source)
            .and_then(|s| s.schema.iter().find(|t| t.name == name))
            .map(|t| t.kind)
        {
            Some(ObjectKind::View) => "view",
            _ => "table",
        }
    }

    /// Runs one statement on a source in the background, then refreshes its schema.
    pub fn exec_on_source(
        &mut self,
        source: u64,
        sql: String,
        success: String,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.source(source).and_then(|s| s.conn.clone()) else {
            self.notify("This data source is not connected.", true, cx);
            return;
        };
        let limits = self.settings.limits();
        let task = cx.background_executor().spawn(async move {
            let mut guard = conn.lock().unwrap_or_else(|e| e.into_inner());
            db::run(&mut guard, &sql, limits, false).map(|_| ())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.notify(success, false, cx),
                    Err(error) => this.notify(error, true, cx),
                }
                this.refresh_source(source, cx);
            });
        })
        .detach();
    }

    /// Every expandable node key, used by "Expand All".
    fn all_tree_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        for source in &self.sources {
            let id = source.cfg.id;
            keys.push(format!("ds:{id}"));
            for table in &source.schema {
                keys.extend(schema_keys(id, &table.schema));
                if source.cfg.kind == Kind::Redis {
                    for (at, _) in table.label.match_indices(':') {
                        keys.push(format!(
                            "ds:{id}/s:{}/k:{}",
                            table.schema,
                            &table.label[..=at]
                        ));
                    }
                }
                let key = format!("t:{id}:{}", table.name);
                keys.extend(
                    ["columns", "keys", "indexes", "fks"].map(|folder| format!("{key}/{folder}")),
                );
                keys.push(key);
            }
        }
        keys
    }

    /// Selects the object shown in the active tab, like DataGrip's "Select Opened Object".
    fn locate_active(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let source = tab.source;
        let name = tab.title.trim_end_matches(" [DDL]").to_owned();
        let Some(kind) = self
            .source(source)
            .and_then(|s| s.schema.iter().find(|t| t.name == name))
            .map(|t| t.kind)
        else {
            self.selected_source = Some(source);
            self.selected_node = Some(format!("ds:{source}"));
            return;
        };
        self.show_explorer = true;
        let schema = self
            .source(source)
            .and_then(|s| s.schema.iter().find(|t| t.name == name))
            .map(|t| t.schema.clone())
            .unwrap_or_default();
        let _ = kind;
        self.expanded.insert(format!("ds:{source}"));
        self.expanded.extend(schema_keys(source, &schema));
        self.select(format!("t:{source}:{name}"), source, Some(name));
    }

    // ---- selection --------------------------------------------------------------

    pub fn select(&mut self, key: String, source: u64, table: Option<String>) {
        self.selected_node = Some(key);
        self.selected_source = Some(source);
        self.selected_table = table.map(|t| (source, t));
    }

    pub fn toggle(&mut self, key: &str) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_owned());
        }
    }

    // ---- menus ------------------------------------------------------------------

    pub fn open_menu(&mut self, pos: Point<Pixels>, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.menu = Some(Menu {
            pos,
            items,
            open_sub: None,
        });
        cx.notify();
    }

    /// Click handler that opens the menu returned by `build` just below the pointer.
    pub fn menu_on_click(
        cx: &mut Context<Self>,
        build: impl Fn(&Self) -> Vec<MenuItem> + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &ClickEvent, _, cx| {
            let items = build(this);
            let position = event.position();
            this.open_menu(point(position.x - px(8.), position.y + px(12.)), items, cx);
        })
    }

    pub fn on_act(
        cx: &mut Context<Self>,
        act: Act,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| this.do_act(act.clone(), window, cx))
    }

    pub fn project_menu(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::header("Project: default").icon(IconName::Folder),
            MenuItem::sep(),
            MenuItem::new("Reveal Project in Finder", Act::RevealProject)
                .icon(IconName::FolderOpen),
            MenuItem::new("Settings…", Act::OpenSettings)
                .key("⌘,")
                .icon(IconName::Settings),
            MenuItem::sep(),
            MenuItem::new("Quit DBCraft", Act::Quit).key("⌘Q"),
        ]
    }

    pub fn vcs_menu(&self) -> Vec<MenuItem> {
        let mut items = match &self.git_branch {
            Some(branch) => vec![
                MenuItem::header(format!("Git branch: {branch}")).icon(IconName::GitBranch),
                MenuItem::sep(),
                MenuItem::new("Commit All Changes", Act::GitCommit).icon(IconName::Check),
            ],
            None => vec![
                MenuItem::header("Project is not under version control"),
                MenuItem::sep(),
                MenuItem::new("Create Git Repository", Act::GitInit).icon(IconName::GitBranch),
            ],
        };
        items.push(
            MenuItem::new("Reveal Project in Finder", Act::RevealProject)
                .icon(IconName::FolderOpen),
        );
        items
    }

    pub fn more_menu(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::new("Search Everywhere", Act::OpenSearch)
                .key("⇧⌘A")
                .icon(IconName::Search),
            MenuItem::new("New Data Source…", Act::NewDataSource).icon(IconName::Database),
            MenuItem::new("Settings…", Act::OpenSettings)
                .key("⌘,")
                .icon(IconName::Settings),
            MenuItem::new("Keyboard Shortcuts", Act::OpenKeymap),
            MenuItem::sep(),
            MenuItem::new("Reset Layout", Act::ResetLayout),
            MenuItem::new("Online Help", Act::OpenHelp).icon(IconName::BookOpen),
        ]
    }

    pub fn new_source_menu(&self) -> Vec<MenuItem> {
        Kind::ALL
            .into_iter()
            .map(|kind| {
                let mut item =
                    MenuItem::new(kind.label(), Act::NewDataSourceOf(kind)).icon(kind_icon(kind));
                item.engine = Some(kind);
                item
            })
            .collect()
    }

    pub fn add_menu(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::sub("Data Source", self.new_source_menu()).icon(IconName::Database),
            MenuItem::new("Query Console", Act::NewConsole(None))
                .key("⌘T")
                .icon(IconName::SquareTerminal),
        ]
    }

    pub fn view_menu(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::new("Show Column Types", Act::ToggleColumnTypes)
                .checked(self.settings.show_column_types),
            MenuItem::new("Show System Tables", Act::ToggleSystemTables)
                .checked(self.settings.show_system_tables),
        ]
    }

    pub fn source_menu(&self, id: u64) -> Vec<MenuItem> {
        let inactive = self
            .source(id)
            .is_some_and(|s| matches!(s.load, Load::Inactive));
        let name = self
            .source(id)
            .map(|s| s.cfg.name.clone())
            .unwrap_or_default();
        vec![
            MenuItem::new("Properties…", Act::EditDataSource(id))
                .key("⌘;")
                .icon(IconName::Settings2),
            MenuItem::sub(
                "New",
                vec![
                    MenuItem::new("Query Console", Act::NewConsole(Some(id)))
                        .key("⇧⌘L")
                        .icon(IconName::SquareTerminal),
                    MenuItem::sub("Data Source", self.new_source_menu()).icon(IconName::Database),
                ],
            )
            .icon(IconName::Plus),
            MenuItem::sub(
                "Copy/Paste",
                vec![MenuItem::new("Copy Name", Act::CopyText(name)).icon(IconName::Copy)],
            ),
            MenuItem::new("Refresh", Act::RefreshSource(id))
                .key("⌘R")
                .icon(IconName::RefreshCw),
            MenuItem::new(
                if self.source_kind(id) == Kind::Sqlite {
                    "Schemas"
                } else {
                    "Choose Schemas…"
                },
                Act::PickSchemas(id),
            )
            .icon(IconName::Layers),
            if inactive {
                MenuItem::new("Activate", Act::ToggleActive(id)).icon(IconName::Plug)
            } else {
                MenuItem::new("Deactivate", Act::ToggleActive(id)).icon(IconName::Unplug)
            },
            MenuItem::sep(),
            MenuItem::new("Rename…", Act::EditDataSource(id)),
            MenuItem::sep(),
            MenuItem::new("Remove Data Source…", Act::RemoveDataSource(id)).icon(IconName::Trash),
        ]
    }

    pub fn schema_menu(&self, id: u64) -> Vec<MenuItem> {
        vec![
            MenuItem::sub(
                "New",
                vec![
                    MenuItem::new("Query Console", Act::NewConsole(Some(id)))
                        .key("⇧⌘L")
                        .icon(IconName::SquareTerminal),
                ],
            )
            .icon(IconName::Plus),
            MenuItem::new("Refresh", Act::RefreshSource(id))
                .key("⌘R")
                .icon(IconName::RefreshCw),
        ]
    }

    pub fn table_menu(&self, source: u64, table: &str) -> Vec<MenuItem> {
        let is_view = self
            .source(source)
            .and_then(|s| s.schema.iter().find(|t| t.name == table))
            .is_some_and(|t| t.kind == ObjectKind::View);
        let mut items = vec![
            MenuItem::sub(
                "New",
                vec![
                    MenuItem::new("Query Console", Act::NewConsole(Some(source)))
                        .key("⇧⌘L")
                        .icon(IconName::SquareTerminal),
                ],
            )
            .icon(IconName::Plus),
            MenuItem::sub(
                "Copy/Paste",
                vec![
                    MenuItem::new("Copy Name", Act::CopyText(table.into())).icon(IconName::Copy),
                    MenuItem::new("Copy DDL", Act::CopyDdl(source, table.into())),
                ],
            ),
            MenuItem::new("Refresh", Act::RefreshSource(source))
                .key("⌘R")
                .icon(IconName::RefreshCw),
            MenuItem::sep(),
        ];
        if !is_view {
            items
                .push(MenuItem::new("Rename…", Act::RenameObject(source, table.into())).key("⇧F6"));
            items.push(MenuItem::sep());
        }
        items.push(MenuItem::sub(
            "Navigation",
            vec![
                MenuItem::new("Jump to Data", Act::OpenTable(source, table.into()))
                    .icon(IconName::Table2),
                MenuItem::new("Jump to DDL", Act::OpenDdl(source, table.into()))
                    .icon(IconName::CodeXml),
            ],
        ));
        items.push(MenuItem::sep());
        items.push(
            MenuItem::new("Drop…", Act::DropObject(source, table.into())).icon(IconName::Trash),
        );
        items
    }

    pub fn explorer_options_menu(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::new("Expand All", Act::ExpandAll).icon(IconName::ChevronsUpDown),
            MenuItem::new("Collapse All", Act::CollapseAll).icon(IconName::ChevronsDownUp),
            MenuItem::sep(),
            MenuItem::new("Show Column Types", Act::ToggleColumnTypes)
                .checked(self.settings.show_column_types),
            MenuItem::new("Show System Tables", Act::ToggleSystemTables)
                .checked(self.settings.show_system_tables),
        ]
    }

    pub fn source_picker_menu(&self) -> Vec<MenuItem> {
        let current = self.tabs.get(self.active).map(|t| t.source);
        let mut items: Vec<MenuItem> = self
            .sources
            .iter()
            .map(|s| {
                MenuItem::new(s.cfg.name.clone(), Act::SetTabSource(s.cfg.id))
                    .checked(current == Some(s.cfg.id))
                    .icon(IconName::Database)
            })
            .collect();
        items.push(MenuItem::sep());
        items.push(MenuItem::new("New Data Source…", Act::NewDataSource));
        items
    }

    pub fn tx_menu(&self) -> Vec<MenuItem> {
        let manual = self.tabs.get(self.active).is_some_and(|t| t.manual_tx);
        vec![
            MenuItem::new(
                "Auto (commit after each statement)",
                Act::SetTxManual(false),
            )
            .checked(!manual),
            MenuItem::new(
                "Manual (commit or roll back yourself)",
                Act::SetTxManual(true),
            )
            .checked(manual),
        ]
    }

    // ---- actions ----------------------------------------------------------------

    pub fn do_act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match act {
            Act::NewDataSource => self.open_ds_form(None, Kind::Postgres, window, cx),
            Act::NewDataSourceOf(kind) => self.open_ds_form(None, kind, window, cx),
            Act::EditDataSource(id) => self.open_ds_form(Some(id), Kind::Postgres, window, cx),
            Act::RemoveDataSource(id) => {
                if let Some(name) = self.source(id).map(|s| s.cfg.name.clone()) {
                    self.modal = Some(Modal::Confirm {
                        message: format!(
                            "Remove data source \"{name}\"? Its open tabs will be closed. Database files are not deleted."
                        ),
                        confirm_label: "Remove",
                        act: Act::ConfirmRemove(id),
                    });
                }
            }
            Act::ConfirmRemove(id) => {
                self.close_overlay(window, cx);
                self.remove_source(id, cx);
            }
            Act::RefreshSource(id) => self.refresh_source(id, cx),
            Act::RefreshAll => {
                let ids: Vec<u64> = self.sources.iter().map(|s| s.cfg.id).collect();
                for id in ids {
                    self.refresh_source(id, cx);
                }
            }
            Act::RevealSource(id) => {
                self.show_explorer = true;
                self.expanded.insert(format!("ds:{id}"));
                self.expand_source_defaults(id);
                self.select(format!("ds:{id}"), id, None);
            }
            Act::NewConsole(source) => self.new_console(source, None, window, cx),
            Act::OpenTable(source, name) => {
                self.select(format!("t:{source}:{name}"), source, Some(name.clone()));
                self.open_table(source, &name, window, cx);
            }
            Act::OpenDdl(source, name) => self.open_ddl(source, &name, window, cx),
            Act::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Act::CopyCell(row, column) => {
                let value = self
                    .tabs
                    .get(self.active)
                    .and_then(|t| t.result.as_ref())
                    .and_then(|r| r.rows.get(row)?.get(column).cloned());
                if let Some(value) = value {
                    cx.write_to_clipboard(ClipboardItem::new_string(value));
                }
            }
            Act::CopyRow(row, csv) => {
                let result = self.tabs.get(self.active).and_then(|t| t.result.as_ref());
                if let Some((result, row)) = result.and_then(|r| Some((r, r.rows.get(row)?))) {
                    let text = if csv {
                        db::rows_csv(&result.columns, std::iter::once(row))
                    } else {
                        row.join("\t")
                    };
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            Act::GotoTab(id) => {
                if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
                    self.activate(index, cx);
                }
            }
            Act::CloseTab(id) => self.close_tab(id, cx),
            Act::CloseOthers(id) => {
                self.tabs.retain(|t| t.id == id);
                self.active = 0;
            }
            Act::CloseAll => {
                self.tabs.clear();
                self.active = 0;
            }
            Act::OpenSettings => self.modal = Some(Modal::Settings),
            Act::OpenKeymap => self.modal = Some(Modal::Keymap),
            Act::OpenSearch => self.open_search(window, cx),
            Act::OpenNotifications => {
                self.unread = false;
                self.modal = if matches!(self.modal, Some(Modal::Notifications)) {
                    None
                } else {
                    Some(Modal::Notifications)
                };
            }
            Act::ToggleExplorer => self.show_explorer = !self.show_explorer,
            Act::ToggleResults => self.show_results = !self.show_results,
            Act::ToggleFiles => self.show_files = !self.show_files,
            Act::ResetLayout => {
                self.show_explorer = true;
                self.show_files = true;
                self.show_results = true;
            }
            Act::ToggleColumnTypes => {
                self.settings.show_column_types = !self.settings.show_column_types;
                self.save_settings(cx);
            }
            Act::ToggleSystemTables => {
                self.settings.show_system_tables = !self.settings.show_system_tables;
                self.save_settings(cx);
            }
            Act::SetTabSource(id) => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.source = id;
                    tab.in_tx = false;
                }
            }
            Act::SetTxManual(manual) => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.manual_tx = manual;
                }
            }
            Act::Commit => self.finish_tx(true, cx),
            Act::Rollback => self.finish_tx(false, cx),
            Act::CopyCsv => {
                if let Some(csv) = self.tabs.get(self.active).and_then(csv_of) {
                    cx.write_to_clipboard(ClipboardItem::new_string(csv));
                    self.copied = true;
                }
            }
            Act::ExportCsv => self.export_csv(cx),
            Act::GitInit => self.run_git(true, cx),
            Act::GitCommit => self.run_git(false, cx),
            Act::RevealProject => {
                let _ = std::fs::create_dir_all(&self.project);
                cx.reveal_path(&self.project);
            }
            Act::OpenHelp => cx.open_url(HELP_URL),
            Act::ClearNotes => {
                self.notes.clear();
                self.unread = false;
            }
            Act::ToggleActive(id) => {
                let active = self
                    .source(id)
                    .is_some_and(|s| matches!(s.load, Load::Ready | Load::Loading));
                if active {
                    self.disconnect(id, cx);
                } else {
                    self.connect(id, cx);
                }
            }
            Act::RefreshSelected => match self.selected_source {
                Some(id) => self.refresh_source(id, cx),
                None => self.do_act(Act::RefreshAll, window, cx),
            },
            Act::OpenProperties => {
                if let Some(id) = self.current_source() {
                    self.open_ds_form(Some(id), Kind::Postgres, window, cx);
                }
            }
            Act::ExpandAll => {
                self.show_explorer = true;
                let keys = self.all_tree_keys();
                self.expanded.extend(keys);
            }
            Act::CollapseAll => self.expanded.clear(),
            Act::LocateActive => self.locate_active(),
            Act::CopyDdl(source, name) => {
                let ddl = self
                    .source(source)
                    .and_then(|s| s.schema.iter().find(|t| t.name == name))
                    .map(|t| t.ddl.clone());
                if let Some(ddl) = ddl {
                    cx.write_to_clipboard(ClipboardItem::new_string(ddl));
                }
            }
            Act::PickSchemas(id) => self.open_schema_picker(id, cx),
            Act::RenameObject(source, name) => self.open_rename(source, name, window, cx),
            Act::DropObject(source, name) => {
                let kind = self.object_kind_word(source, &name);
                self.modal = Some(Modal::Confirm {
                    message: format!(
                        "Drop {kind} \"{name}\"? This permanently deletes it and its data from the database."
                    ),
                    confirm_label: "Drop",
                    act: Act::ConfirmDrop(source, name),
                });
            }
            Act::ConfirmDrop(source, name) => {
                self.close_overlay(window, cx);
                let is_view = self.object_kind_word(source, &name) == "view";
                let text = self.source_kind(source).drop_text(&name, is_view);
                self.exec_on_source(source, text, format!("Dropped \"{name}\""), cx);
            }
            Act::Quit => cx.quit(),
        }
        cx.notify();
    }

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.modal = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn run_git(&mut self, init: bool, cx: &mut Context<Self>) {
        let dir = self.project.clone();
        let _ = store::save_sources(
            &dir,
            &self
                .sources
                .iter()
                .map(|s| s.cfg.clone())
                .collect::<Vec<_>>(),
        );
        let task = cx.background_executor().spawn(async move {
            let result = if init {
                store::git::init(&dir)
                    .map(|_| "Git repository created in the project folder".to_owned())
            } else {
                store::git::commit_all(&dir, "Update DBCraft project")
            };
            (result, store::git::branch(&dir))
        });
        cx.spawn(async move |this, cx| {
            let (result, branch) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.git_branch = branch;
                match result {
                    Ok(text) => this.notify(text, false, cx),
                    Err(error) => this.notify(format!("Git: {error}"), true, cx),
                }
            });
        })
        .detach();
    }

    fn export_csv(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let Some(csv) = csv_of(tab) else { return };
        let name = format!("{}.csv", tab.title);
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let receiver = cx.prompt_for_new_path(&home, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let written = std::fs::write(&path, csv);
            let _ = this.update(cx, |this, cx| match written {
                Ok(()) => this.notify(format!("Exported to {}", path.display()), false, cx),
                Err(error) => this.notify(format!("Export failed: {error}"), true, cx),
            });
        })
        .detach();
    }

    // ---- title bar ----------------------------------------------------------------

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let left = div()
            .flex_1()
            .flex()
            .items_center()
            .gap_1()
            .pl(px(78.))
            .child(
                chip("project")
                    .child(
                        div()
                            .size(px(20.))
                            .rounded(px(5.))
                            .bg(rgb(PROJECT))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0xffffff))
                            .child("D"),
                    )
                    .child("default")
                    .child(icon(IconName::ChevronDown, 12., MUTED))
                    .on_click(Self::menu_on_click(cx, |this| this.project_menu())),
            )
            .child(
                chip("vcs")
                    .child(icon(IconName::GitBranch, 14., MUTED))
                    .child(
                        self.git_branch
                            .clone()
                            .unwrap_or_else(|| "Version Control".into()),
                    )
                    .child(icon(IconName::ChevronDown, 12., MUTED))
                    .on_click(Self::menu_on_click(cx, |this| this.vcs_menu())),
            );

        let center = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                tool_button(
                    "tb-explorer",
                    IconName::Database,
                    "Database Explorer  ⌘1",
                    self.show_explorer,
                )
                .on_click(Self::on_act(cx, Act::ToggleExplorer)),
            )
            .child(
                tool_button("tb-results", IconName::Table2, "Results", self.show_results)
                    .on_click(Self::on_act(cx, Act::ToggleResults)),
            )
            .child(
                tool_button("tb-files", IconName::Folder, "Files", self.show_files)
                    .on_click(Self::on_act(cx, Act::ToggleFiles)),
            )
            .child(
                tool_button(
                    "tb-console",
                    IconName::SquareTerminal,
                    "New Query Console  ⌘T",
                    false,
                )
                .on_click(Self::on_act(cx, Act::NewConsole(None))),
            )
            .child(
                tool_button("tb-more", IconName::Ellipsis, "More", false)
                    .on_click(Self::menu_on_click(cx, |this| this.more_menu())),
            );

        let right = div()
            .flex_1()
            .flex()
            .items_center()
            .justify_end()
            .gap_1()
            .pr_2()
            .child(
                chip("new-console")
                    .child(icon(IconName::SquareTerminal, 14., TEXT))
                    .child("New Console")
                    .on_click(Self::on_act(cx, Act::NewConsole(None))),
            )
            .child(div().w(px(1.)).h(px(16.)).mx_1().bg(rgb(BORDER)))
            .child(
                tool_button("search", IconName::Search, "Search Everywhere  ⇧⌘A", false)
                    .on_click(Self::on_act(cx, Act::OpenSearch)),
            )
            .child(
                tool_button("settings", IconName::Settings, "Settings  ⌘,", false)
                    .on_click(Self::on_act(cx, Act::OpenSettings)),
            );

        div()
            .id("title-bar")
            .h(px(TITLE_BAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(rgb(FRAME))
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                if event.click_count == 2 {
                    window.titlebar_double_click();
                } else {
                    window.start_window_move();
                }
            })
            .child(left)
            .child(center)
            .child(right)
    }

    // ---- database explorer ----------------------------------------------------------

    fn explorer_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(38.))
            .flex_shrink_0()
            .pl_3()
            .pr_2()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Database Explorer"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        tool_button(
                            "ex-locate",
                            IconName::Crosshair,
                            "Select Opened Object",
                            false,
                        )
                        .on_click(Self::on_act(cx, Act::LocateActive)),
                    )
                    .child(
                        tool_button("ex-expand", IconName::ChevronsUpDown, "Expand All", false)
                            .on_click(Self::on_act(cx, Act::ExpandAll)),
                    )
                    .child(
                        tool_button(
                            "ex-collapse",
                            IconName::ChevronsDownUp,
                            "Collapse All",
                            false,
                        )
                        .on_click(Self::on_act(cx, Act::CollapseAll)),
                    )
                    .child(
                        tool_button("ex-options", IconName::EllipsisVertical, "Options", false)
                            .on_click(Self::menu_on_click(cx, |this| this.explorer_options_menu())),
                    )
                    .child(
                        tool_button("ex-hide", IconName::Minus, "Hide", false)
                            .on_click(Self::on_act(cx, Act::ToggleExplorer)),
                    ),
            )
    }

    fn explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_table = self.selected_table.clone();
        let selected_source = self.selected_source;
        let has_table = selected_table.is_some();
        let source_state = selected_source
            .and_then(|id| self.source(id))
            .map(|s| matches!(s.load, Load::Ready | Load::Loading));
        let disabled = |button: Stateful<Div>, enabled: bool| {
            if enabled { button } else { button.opacity(0.4) }
        };
        let toolbar = div()
            .h(px(34.))
            .px_2()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                tool_button("ex-new", IconName::Plus, "New", false)
                    .on_click(Self::menu_on_click(cx, |this| this.add_menu())),
            )
            .child(
                disabled(
                    tool_button(
                        "ex-props",
                        IconName::Settings2,
                        "Data Source Properties  ⌘;",
                        false,
                    ),
                    selected_source.is_some(),
                )
                .when_some(selected_source, |b, id| {
                    b.on_click(Self::on_act(cx, Act::EditDataSource(id)))
                }),
            )
            .child(separator())
            .child(
                tool_button("ex-refresh", IconName::RefreshCw, "Refresh  ⌘R", false).on_click(
                    Self::on_act(
                        cx,
                        selected_source
                            .map(Act::RefreshSource)
                            .unwrap_or(Act::RefreshAll),
                    ),
                ),
            )
            .child({
                let active = source_state.unwrap_or(true);
                let button = if active {
                    tool_button(
                        "ex-deactivate",
                        IconName::Unplug,
                        "Deactivate Data Source",
                        false,
                    )
                } else {
                    tool_button(
                        "ex-deactivate",
                        IconName::Plug,
                        "Activate Data Source",
                        false,
                    )
                };
                disabled(button, selected_source.is_some()).when_some(selected_source, |b, id| {
                    b.on_click(Self::on_act(cx, Act::ToggleActive(id)))
                })
            })
            .child(separator())
            .child(
                disabled(
                    tool_button(
                        "ex-console",
                        IconName::SquareTerminal,
                        "Jump to Query Console  ⇧⌘L",
                        false,
                    ),
                    true,
                )
                .on_click(Self::on_act(cx, Act::NewConsole(selected_source))),
            )
            .child({
                let (source, table) = selected_table.clone().unwrap_or_default();
                disabled(
                    tool_button("ex-data", IconName::Table2, "Open Table Data", false),
                    has_table,
                )
                .when(has_table, |b| {
                    b.on_click(Self::on_act(cx, Act::OpenTable(source, table)))
                })
            })
            .child({
                let (source, table) = selected_table.clone().unwrap_or_default();
                disabled(text_button("ex-ddl", "DDL", "Open DDL"), has_table).when(has_table, |b| {
                    b.on_click(Self::on_act(cx, Act::OpenDdl(source, table)))
                })
            })
            .child(separator())
            .child(
                tool_button("ex-view", IconName::Eye, "View Options", false)
                    .on_click(Self::menu_on_click(cx, |this| this.view_menu())),
            );

        let mut tree = div()
            .id("db-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py_1()
            .flex()
            .flex_col();
        if self.sources.is_empty() {
            tree = tree.child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_color(rgb(MUTED))
                    .child("No data sources.")
                    .child(
                        div()
                            .id("empty-add")
                            .text_color(rgb(DB_ICON))
                            .hover(|s| s.underline())
                            .child("Create a data source")
                            .on_click(Self::on_act(cx, Act::NewDataSource)),
                    ),
            );
        }
        for source in &self.sources {
            tree = self.source_rows(source, tree, cx);
        }
        island()
            .w(px(300.))
            .flex_shrink_0()
            .child(self.explorer_header(cx))
            .child(toolbar)
            .child(tree)
    }

    /// A folder row (schema, tables, columns, keys…). Clicking toggles it and keeps `table` selected.
    #[allow(clippy::too_many_arguments)]
    fn folder_row(
        &self,
        tree: Stateful<Div>,
        key: String,
        depth: usize,
        label: impl Into<SharedString>,
        count: Option<usize>,
        (glyph, color): (IconName, u32),
        (source, table): (u64, Option<String>),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut row = tree_row(
            SharedString::from(key.clone()),
            depth,
            Some(self.expanded.contains(&key)),
            icon(glyph, 14., color),
            label,
            self.selected_node.as_deref() == Some(key.as_str()),
        );
        if let Some(count) = count {
            row = row.child(hint(count.to_string()));
        }
        let menu_key = key.clone();
        tree.child(
            row.on_click(cx.listener(move |this, _, _, cx| {
                this.select(key.clone(), source, table.clone());
                this.toggle(&key);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.selected_node = Some(menu_key.clone());
                    this.selected_source = Some(source);
                    let items = this.schema_menu(source);
                    this.open_menu(event.position, items, cx);
                }),
            ),
        )
    }

    fn source_rows(
        &self,
        source: &Source,
        mut tree: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = source.cfg.id;
        let open = |key: &str| self.expanded.contains(key);
        let key = format!("ds:{id}");
        let color = match source.load {
            Load::Loading | Load::Inactive => FAINT,
            Load::Ready => kind_color(source.cfg.kind),
            Load::Failed(_) => ERROR,
        };
        let mut row = tree_row(
            SharedString::from(key.clone()),
            0,
            Some(open(&key)),
            kind_glyph(
                source.cfg.kind,
                15.,
                color,
                !matches!(source.load, Load::Ready),
            ),
            source.cfg.name.clone(),
            self.selected_node.as_deref() == Some(key.as_str()),
        );
        row = match &source.load {
            Load::Loading => row.child(hint("connecting…")),
            Load::Inactive => row.child(hint("inactive")),
            Load::Failed(_) => row.child(div().text_color(rgb(ERROR)).child("failed")),
            Load::Ready => row.child(badge(
                source
                    .schema
                    .iter()
                    .filter(|t| !t.system)
                    .count()
                    .to_string(),
            )),
        };
        let click_key = key.clone();
        tree = tree.child(
            row.on_click(cx.listener(move |this, _, _, cx| {
                this.select(click_key.clone(), id, None);
                this.toggle(&click_key);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.select(format!("ds:{id}"), id, None);
                    let items = this.source_menu(id);
                    this.open_menu(event.position, items, cx);
                }),
            ),
        );
        if !open(&key) {
            return tree;
        }
        if let Load::Failed(error) = &source.load {
            return tree.child(
                div()
                    .pl(px(40.))
                    .pr_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(ERROR))
                    .child(error.clone()),
            );
        }

        let show = |t: &&TableInfo| self.settings.show_system_tables || !t.system;
        let kind = source.cfg.kind;
        let mut schemas: Vec<String> = Vec::new();
        for table in source.schema.iter().filter(show) {
            if !schemas.contains(&table.schema) {
                schemas.push(table.schema.clone());
            }
        }
        // Namespaces that exist but are empty still deserve a folder.
        let configured: Vec<String> = match kind {
            Kind::Sqlite => vec!["main".into()],
            Kind::Redis => {
                let db = source.cfg.database.trim_start_matches("db");
                vec![format!("db{}", if db.is_empty() { "0" } else { db })]
            }
            _ if !source.cfg.schemas.is_empty() => source.cfg.schemas.clone(),
            _ if !source.cfg.database.is_empty() => vec![source.cfg.database.clone()],
            _ => Vec::new(),
        };
        for schema in configured {
            if !schemas.contains(&schema) {
                schemas.push(schema);
            }
        }
        for schema in schemas {
            let [schema_key, tables_key, views_key] = schema_keys(id, &schema);
            tree = self.folder_row(
                tree,
                schema_key.clone(),
                1,
                schema.clone(),
                None,
                (IconName::Layers, MUTED),
                (id, None),
                cx,
            );
            if !open(&schema_key) {
                continue;
            }
            let in_schema = |t: &&TableInfo| t.schema == schema;
            let tables: Vec<&TableInfo> = source
                .schema
                .iter()
                .filter(|t| t.kind == ObjectKind::Table)
                .filter(show)
                .filter(in_schema)
                .collect();
            let views: Vec<&TableInfo> = source
                .schema
                .iter()
                .filter(|t| t.kind == ObjectKind::View)
                .filter(show)
                .filter(in_schema)
                .collect();
            for (folder_key, label, items) in [
                (tables_key, kind.object_word(), tables),
                (views_key, "views", views),
            ] {
                if label == "views" && items.is_empty() {
                    continue;
                }
                tree = self.folder_row(
                    tree,
                    folder_key.clone(),
                    2,
                    label,
                    Some(items.len()),
                    (IconName::Folder, DB_ICON),
                    (id, None),
                    cx,
                );
                if !open(&folder_key) {
                    continue;
                }
                if kind == Kind::Redis {
                    tree = self.key_tree(id, &schema, &items, "", 3, tree, cx);
                }
                for table in items {
                    tree = if kind == Kind::Redis {
                        tree
                    } else {
                        self.table_rows(id, table, 3, None, tree, cx)
                    };
                }
            }
        }
        tree
    }

    /// Redis keys grouped into folders by their `:`-separated prefixes.
    #[allow(clippy::too_many_arguments)]
    fn key_tree(
        &self,
        id: u64,
        schema: &str,
        items: &[&TableInfo],
        prefix: &str,
        depth: usize,
        mut tree: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut folders: Vec<(String, Vec<&TableInfo>)> = Vec::new();
        let mut leaves: Vec<(&TableInfo, String)> = Vec::new();
        for table in items {
            let rest = &table.label[prefix.len()..];
            match rest.split_once(':') {
                Some((head, _)) if !head.is_empty() => {
                    match folders.iter_mut().find(|(name, _)| name == head) {
                        Some((_, group)) => group.push(table),
                        None => folders.push((head.to_owned(), vec![table])),
                    }
                }
                _ => leaves.push((table, rest.to_owned())),
            }
        }
        for (name, group) in folders {
            let path = format!("{prefix}{name}:");
            let key = format!("ds:{id}/s:{schema}/k:{path}");
            tree = self.folder_row(
                tree,
                key.clone(),
                depth,
                name,
                Some(group.len()),
                (IconName::Folder, DB_ICON),
                (id, None),
                cx,
            );
            if self.expanded.contains(&key) {
                tree = self.key_tree(id, schema, &group, &path, depth + 1, tree, cx);
            }
        }
        for (table, shown) in leaves {
            tree = self.table_rows(id, table, depth, Some(shown), tree, cx);
        }
        tree
    }

    fn table_rows(
        &self,
        id: u64,
        table: &TableInfo,
        base: usize,
        shown: Option<String>,
        mut tree: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = format!("t:{id}:{}", table.name);
        let name = table.name.clone();
        let glyph = if table.kind == ObjectKind::View {
            IconName::Eye
        } else {
            IconName::Table2
        };
        let (click_name, menu_name) = (name.clone(), name.clone());
        let mut row = tree_row(
            SharedString::from(key.clone()),
            base,
            Some(self.expanded.contains(&key)),
            icon(glyph, 14., TABLE_ICON),
            shown.unwrap_or_else(|| table.label.clone()),
            self.selected_node.as_deref() == Some(key.as_str()),
        );
        if !table.note.is_empty() {
            row = row.child(hint(table.note.clone()));
        }
        tree = tree.child(
            row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let key = format!("t:{id}:{click_name}");
                this.select(key.clone(), id, Some(click_name.clone()));
                if event.click_count() >= 2 {
                    this.open_table(id, &click_name, window, cx);
                } else {
                    this.toggle(&key);
                    if this.expanded.contains(&key) {
                        // Like DataGrip: expanding a table also opens its sub-folders.
                        for folder in ["columns", "keys", "indexes", "fks"] {
                            this.expanded.insert(format!("{key}/{folder}"));
                        }
                    }
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.select(format!("t:{id}:{menu_name}"), id, Some(menu_name.clone()));
                    let items = this.table_menu(id, &menu_name);
                    this.open_menu(event.position, items, cx);
                }),
            ),
        );
        if !self.expanded.contains(&key) {
            return tree;
        }
        let open = |folder: &str| self.expanded.contains(&format!("{key}/{folder}"));
        let target = |t: &TableInfo| (id, Some(t.name.clone()));
        let leaf = |tree: Stateful<Div>,
                    leaf_key: String,
                    glyph: Icon,
                    label: String,
                    detail: Option<String>,
                    cx: &mut Context<Self>| {
            let mut row = tree_row(
                SharedString::from(leaf_key.clone()),
                base + 2,
                None,
                glyph,
                label,
                self.selected_node.as_deref() == Some(leaf_key.as_str()),
            );
            if let Some(detail) = detail {
                row = row.child(hint(detail));
            }
            let table_name = table.name.clone();
            tree.child(row.on_click(cx.listener(move |this, _, _, cx| {
                this.select(leaf_key.clone(), id, Some(table_name.clone()));
                cx.notify();
            })))
        };

        // columns
        tree = self.folder_row(
            tree,
            format!("{key}/columns"),
            base + 1,
            "columns",
            Some(table.columns.len()),
            (IconName::Folder, DB_ICON),
            target(table),
            cx,
        );
        if open("columns") {
            for column in &table.columns {
                let (glyph, color) = if column.primary_key {
                    (IconName::KeyRound, KEY_ICON)
                } else if column.not_null {
                    (IconName::Columns3, DB_ICON)
                } else {
                    (IconName::Columns3, MUTED)
                };
                let detail = self.settings.show_column_types.then(|| {
                    let mut text = column.ty.clone();
                    if column.auto_increment {
                        text.push_str(" (auto increment)");
                    }
                    if let Some(default) = &column.default {
                        text.push_str(&format!(" = {default}"));
                    }
                    text
                });
                tree = leaf(
                    tree,
                    format!("{key}/columns/{}", column.name),
                    icon(glyph, 13., color),
                    column.name.clone(),
                    detail,
                    cx,
                );
            }
        }

        // keys
        if !table.keys.is_empty() {
            tree = self.folder_row(
                tree,
                format!("{key}/keys"),
                base + 1,
                "keys",
                Some(table.keys.len()),
                (IconName::Folder, DB_ICON),
                target(table),
                cx,
            );
            if open("keys") {
                for index in &table.keys {
                    let color = if index.primary { KEY_ICON } else { MUTED };
                    tree = leaf(
                        tree,
                        format!("{key}/keys/{}", index.name),
                        icon(IconName::KeyRound, 13., color),
                        index.name.clone(),
                        Some(format!("({})", index.columns.join(", "))),
                        cx,
                    );
                }
            }
        }

        // indexes
        if !table.indexes.is_empty() {
            tree = self.folder_row(
                tree,
                format!("{key}/indexes"),
                base + 1,
                "indexes",
                Some(table.indexes.len()),
                (IconName::Folder, DB_ICON),
                target(table),
                cx,
            );
            if open("indexes") {
                for index in &table.indexes {
                    tree = leaf(
                        tree,
                        format!("{key}/indexes/{}", index.name),
                        icon(IconName::Hash, 13., DB_ICON),
                        index.name.clone(),
                        Some(format!(
                            "({}){}",
                            index.columns.join(", "),
                            if index.unique { " UNIQUE" } else { "" }
                        )),
                        cx,
                    );
                }
            }
        }

        // foreign keys
        if !table.foreign_keys.is_empty() {
            tree = self.folder_row(
                tree,
                format!("{key}/fks"),
                base + 1,
                "foreign keys",
                Some(table.foreign_keys.len()),
                (IconName::Folder, DB_ICON),
                target(table),
                cx,
            );
            if open("fks") {
                for (index, fk) in table.foreign_keys.iter().enumerate() {
                    tree = leaf(
                        tree,
                        format!("{key}/fks/{index}"),
                        icon(IconName::Link, 13., MUTED),
                        format!("({})", fk.columns.join(", ")),
                        Some(format!(
                            "→ {} ({})",
                            fk.target,
                            fk.target_columns.join(", ")
                        )),
                        cx,
                    );
                }
            }
        }
        tree
    }

    // ---- files panel ------------------------------------------------------------------

    fn files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tree = div()
            .id("files-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py_1()
            .flex()
            .flex_col();
        tree = tree.child(
            tree_row(
                "f-root",
                0,
                Some(self.project_open),
                icon(IconName::Folder, 14., FOLDER_ICON),
                "default",
                false,
            )
            .child(hint("~/DBCraftProjects/default"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.project_open = !this.project_open;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let items = this.project_menu();
                    this.open_menu(event.position, items, cx);
                }),
            ),
        );
        if self.project_open {
            tree = tree.child(
                tree_row(
                    "f-scratches",
                    1,
                    Some(self.scratches_open),
                    icon(IconName::SquareTerminal, 14., DB_ICON),
                    "Scratches and Consoles",
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.scratches_open = !this.scratches_open;
                    cx.notify();
                })),
            );
        }
        if self.project_open && self.scratches_open {
            for (index, tab) in self.tabs.iter().enumerate() {
                let id = tab.id;
                tree = tree.child(
                    tree_row(
                        SharedString::from(format!("f-tab-{id}")),
                        2,
                        None,
                        icon(tab_icon(tab.kind), 13., tab_icon_color(tab.kind)),
                        tab.file_name(),
                        index == self.active,
                    )
                    .on_click(Self::on_act(cx, Act::GotoTab(id)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let items = this.tab_menu(id);
                            this.open_menu(event.position, items, cx);
                        }),
                    ),
                );
            }
        }
        island()
            .w(px(280.))
            .flex_shrink_0()
            .child(
                div()
                    .id("files-header")
                    .h(px(38.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Files")
                    .child(icon(IconName::ChevronDown, 12., MUTED))
                    .on_click(Self::menu_on_click(cx, |this| this.project_menu())),
            )
            .child(tree)
    }

    pub fn tab_menu(&self, id: usize) -> Vec<MenuItem> {
        vec![
            MenuItem::new("Close", Act::CloseTab(id)).key("⌘W"),
            MenuItem::new("Close Others", Act::CloseOthers(id)),
            MenuItem::new("Close All", Act::CloseAll),
        ]
    }

    // ---- center ----------------------------------------------------------------------------

    fn welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = div()
            .flex()
            .gap_3()
            .child(
                welcome_button(
                    "w-console",
                    IconName::SquareTerminal,
                    "New Query Console",
                    true,
                )
                .on_click(Self::on_act(cx, Act::NewConsole(None))),
            )
            .child(
                welcome_button("w-source", IconName::Database, "New Data Source", false)
                    .on_click(Self::on_act(cx, Act::NewDataSource)),
            )
            .child(
                welcome_button("w-help", IconName::BookOpen, "Online Help", false)
                    .on_click(Self::on_act(cx, Act::OpenHelp)),
            );
        let shortcut = |label: &'static str, keys: &'static str| {
            div()
                .flex()
                .gap_3()
                .child(
                    div()
                        .w(px(160.))
                        .flex()
                        .justify_end()
                        .text_color(rgb(MUTED))
                        .child(label),
                )
                .child(div().text_color(rgb(DB_ICON)).child(keys))
        };
        let footer = div()
            .flex()
            .gap_4()
            .child(
                footer_item("f-settings", IconName::Settings, "Settings")
                    .on_click(Self::on_act(cx, Act::OpenSettings)),
            )
            .child(
                footer_item("f-keys", IconName::Keyboard, "Keyboard Shortcuts")
                    .on_click(Self::on_act(cx, Act::OpenKeymap)),
            );
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .child(div().flex_1())
            .child(actions)
            .child(
                div()
                    .mt_8()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(shortcut("Run Statement", "⌘ ↵"))
                    .child(shortcut("New Query Console", "⌘ T"))
                    .child(shortcut("Search Everywhere", "⇧ ⌘ A"))
                    .child(shortcut("Toggle Explorer", "⌘ 1")),
            )
            .child(div().flex_1())
            .child(div().pb_5().child(footer))
    }

    fn tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("tab-bar")
            .h(px(38.))
            .flex_shrink_0()
            .flex()
            .items_end()
            .px_2()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(rgb(GRID_LINE))
            .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                let active = index == self.active;
                let id = tab.id;
                div()
                    .id(SharedString::from(format!("tab-{id}")))
                    .group("tab")
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_2()
                    .border_b_2()
                    .border_color(if active { rgb(ACCENT) } else { rgba(0) })
                    .text_color(rgb(if active { TEXT } else { MUTED }))
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(index, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let items = this.tab_menu(id);
                            this.open_menu(event.position, items, cx);
                        }),
                    )
                    .child(icon(tab_icon(tab.kind), 14., tab_icon_color(tab.kind)))
                    .child(tab.title.clone())
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{id}")))
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .invisible()
                            .when(active, |d| d.visible())
                            .group_hover("tab", |s| s.visible())
                            .hover(|s| s.bg(rgb(HOVER)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(id, cx);
                            }))
                            .child(icon(IconName::X, 12., MUTED)),
                    )
            }))
    }

    fn editor_toolbar(&self, tab: &QueryTab, cx: &mut Context<Self>) -> impl IntoElement {
        let runnable = tab.kind != TabKind::Ddl;
        let source_name = self
            .source(tab.source)
            .map(|s| s.cfg.name.clone())
            .unwrap_or_else(|| "No data source".into());
        let run = div()
            .id("run")
            .h(px(26.))
            .px_2()
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap_1()
            .when(runnable && !tab.running, |d| d.hover(|s| s.bg(rgb(HOVER))))
            .when(!runnable || tab.running, |d| d.opacity(0.45))
            .tooltip(|window, cx| Tooltip::new("Execute  ⌘↵").build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.run_active(cx)))
            .child(icon(IconName::Play, 15., RUN))
            .when(tab.running, |d| {
                d.child(div().text_xs().text_color(rgb(MUTED)).child("Running…"))
            });
        let tx_label = match (tab.manual_tx, tab.in_tx) {
            (false, _) => "Tx: Auto",
            (true, false) => "Tx: Manual",
            (true, true) => "Tx: Manual • open",
        };
        div()
            .h(px(36.))
            .flex_shrink_0()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .child(run)
            .when(runnable && self.source_kind(tab.source).is_sql(), |d| {
                d.child(separator())
                    .child(
                        chip("tx-mode")
                            .h(px(24.))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(tx_label)
                            .child(icon(IconName::ChevronDown, 11., MUTED))
                            .on_click(Self::menu_on_click(cx, |this| this.tx_menu())),
                    )
                    .when(tab.manual_tx, |d| {
                        d.child(
                            tool_button("tx-commit", IconName::Check, "Commit", false)
                                .when(!tab.in_tx, |b| b.opacity(0.4))
                                .when(tab.in_tx, |b| b.on_click(Self::on_act(cx, Act::Commit))),
                        )
                        .child(
                            tool_button("tx-rollback", IconName::Undo2, "Roll Back", false)
                                .when(!tab.in_tx, |b| b.opacity(0.4))
                                .when(tab.in_tx, |b| b.on_click(Self::on_act(cx, Act::Rollback))),
                        )
                    })
            })
            .child(div().flex_1())
            .child(
                chip("source-picker")
                    .text_xs()
                    .child(kind_glyph(
                        self.source_kind(tab.source),
                        13.,
                        kind_color(self.source_kind(tab.source)),
                        false,
                    ))
                    .child(if runnable {
                        match self.tab_schema(tab) {
                            schema if schema.is_empty() => source_name.to_string(),
                            schema => format!("{source_name}.{schema}"),
                        }
                    } else {
                        format!("{source_name} (DDL, read-only)")
                    })
                    .child(icon(IconName::ChevronDown, 11., MUTED))
                    .when(runnable, |c| {
                        c.on_click(Self::menu_on_click(cx, |this| this.source_picker_menu()))
                    }),
            )
    }

    fn results(&self, tab: &QueryTab, cx: &mut Context<Self>) -> impl IntoElement {
        let view_tab = |id: &'static str, label: String, glyph: IconName, view: ResultView| {
            let active = tab.view == view;
            div()
                .id(id)
                .h_full()
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .border_b_2()
                .border_color(if active { rgb(ACCENT) } else { rgba(0) })
                .text_color(rgb(if active { TEXT } else { MUTED }))
                .hover(|s| s.text_color(rgb(TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(tab) = this.tabs.get_mut(this.active) {
                        tab.view = view;
                    }
                    cx.notify();
                }))
                .child(icon(glyph, 13., MUTED))
                .child(label)
        };
        let header = div()
            .h(px(34.))
            .flex_shrink_0()
            .px_2()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(GRID_LINE))
            .child(
                div()
                    .px_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Services"),
            )
            .child(view_tab(
                "rv-output",
                "Output".into(),
                IconName::ListTree,
                ResultView::Output,
            ))
            .child(view_tab(
                "rv-grid",
                format!("{} [Result]", tab.title),
                IconName::Table2,
                ResultView::Grid,
            ))
            .child(div().flex_1())
            .child(
                tool_button("hide-results", IconName::Minus, "Hide", false)
                    .on_click(Self::on_act(cx, Act::ToggleResults)),
            );
        let body = match tab.view {
            ResultView::Output => self.output_log(tab).into_any_element(),
            ResultView::Grid => self.grid(tab, cx).into_any_element(),
        };
        div()
            .h(px(320.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(rgb(FRAME))
            .child(header)
            .child(body)
    }

    fn output_log(&self, tab: &QueryTab) -> impl IntoElement {
        let mut log = div()
            .id("output")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .font_family(MONO_FONT)
            .text_xs();
        if tab.log.is_empty() {
            log = log.child(
                div()
                    .text_color(rgb(FAINT))
                    .child("No statements executed yet."),
            );
        }
        for line in &tab.log {
            log = log
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(format!("{}> {}", tab.title, line.sql)),
                )
                .child(
                    div()
                        .pb_2()
                        .text_color(rgb(if line.ok { TEXT } else { ERROR }))
                        .child(if line.ok {
                            line.message.clone()
                        } else {
                            format!("[ERROR] {}", line.message)
                        }),
                );
        }
        log
    }

    fn grid(&self, tab: &QueryTab, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = match (&tab.result, tab.running) {
            (_, true) => "Executing…".to_owned(),
            (Some(r), _) => format!(
                "{} row{}{}",
                r.rows.len(),
                if r.rows.len() == 1 { "" } else { "s" },
                if r.truncated { " (limit reached)" } else { "" }
            ),
            (None, _) => "No result".to_owned(),
        };
        let has_result = tab.result.is_some();
        let editable = tab.data.is_some() && has_result;
        let loaded_rows = tab.result.as_ref().map_or(0, |r| r.rows.len());
        let truncated = tab.result.as_ref().is_some_and(|r| r.truncated);
        let edit_controls: Vec<AnyElement> = match &tab.data {
            None => Vec::new(),
            Some(data) => {
                let limit = self.settings.row_limit;
                let first = data.page * limit + 1;
                let pending = data.edits.len() + data.deleted.len() + data.added.len();
                let dim = |on: bool| if on { 1.0 } else { 0.4 };
                vec![
                    tool_button("pg-prev", IconName::ChevronLeft, "Previous page", false)
                        .opacity(dim(data.page > 0))
                        .when(data.page > 0, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.change_page(-1, cx)))
                        })
                        .into_any_element(),
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(if loaded_rows == 0 {
                            "no rows".to_owned()
                        } else {
                            format!("{first}–{}", first + loaded_rows - 1)
                        })
                        .into_any_element(),
                    tool_button("pg-next", IconName::ChevronRight, "Next page", false)
                        .opacity(dim(truncated))
                        .when(truncated, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.change_page(1, cx)))
                        })
                        .into_any_element(),
                    separator().into_any_element(),
                    tool_button("row-add", IconName::Plus, "Add row", false)
                        .opacity(dim(editable))
                        .when(editable, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx)))
                        })
                        .into_any_element(),
                    tool_button("row-del", IconName::Minus, "Delete selected row", false)
                        .opacity(dim(editable && tab.selected_row.is_some()))
                        .when(editable && tab.selected_row.is_some(), |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.delete_selected(cx)))
                        })
                        .into_any_element(),
                    tool_button("row-submit", IconName::Check, "Submit changes", pending > 0)
                        .opacity(dim(pending > 0))
                        .when(pending > 0, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.submit_edits(cx)))
                        })
                        .into_any_element(),
                    tool_button("row-revert", IconName::Undo2, "Revert changes", false)
                        .opacity(dim(pending > 0))
                        .when(pending > 0, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.revert_edits(cx)))
                        })
                        .into_any_element(),
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(rgb(ACCENT))
                        .child(if pending > 0 {
                            format!("{pending} pending")
                        } else {
                            String::new()
                        })
                        .into_any_element(),
                ]
            }
        };
        let toolbar = div()
            .h(px(32.))
            .flex_shrink_0()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .child(div().px_2().text_xs().text_color(rgb(MUTED)).child(summary))
            .child(separator())
            .child(
                tool_button(
                    "grid-reload",
                    IconName::RefreshCw,
                    "Reload (run again)",
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.run_active(cx))),
            )
            .children(edit_controls)
            .child(div().flex_1())
            .child(
                chip("copy-csv")
                    .text_xs()
                    .when(!has_result, |d| d.opacity(0.4))
                    .child(icon(IconName::Copy, 13., MUTED))
                    .child(if self.copied { "Copied" } else { "Copy CSV" })
                    .when(has_result, |d| d.on_click(Self::on_act(cx, Act::CopyCsv))),
            )
            .child(
                chip("export-csv")
                    .text_xs()
                    .when(!has_result, |d| d.opacity(0.4))
                    .child(icon(IconName::Download, 13., MUTED))
                    .child("Export")
                    .when(has_result, |d| d.on_click(Self::on_act(cx, Act::ExportCsv))),
            );

        let filters = tab.data.as_ref().map(|data| {
            let id = tab.id;
            div()
                .flex_shrink_0()
                .px_2()
                .py_1()
                .flex()
                .flex_col()
                .gap_1()
                .border_b_1()
                .border_color(rgb(GRID_LINE))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(70.))
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("WHERE"),
                        )
                        .child(div().flex_1().child(Input::new(&data.filter)))
                        .child(
                            div()
                                .w(px(70.))
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("ORDER BY"),
                        )
                        .child(div().w(px(260.)).child(Input::new(&data.order)))
                        .child(
                            tool_button("filter-apply", IconName::Play, "Apply filter  ↵", false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reload_table(id, true, cx)
                                })),
                        ),
                )
                .children(
                    data.error
                        .clone()
                        .map(|e| div().text_xs().text_color(rgb(ERROR)).child(e)),
                )
        });
        let area = div().id("grid").flex_1().min_h_0().overflow_scroll();
        let Some(result) = &tab.result else {
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .children(filters)
                .child(toolbar)
                .child(area.p_4().text_color(rgb(FAINT)).child(if tab.running {
                    "Running query…"
                } else {
                    "Run a statement to see its result  ⌘↵"
                }));
        };

        let widths: Vec<f32> = result
            .columns
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let longest = result
                    .rows
                    .iter()
                    .map(|r| r[i].chars().count())
                    .max()
                    .unwrap_or(0);
                (longest.max(name.chars().count() + 4) as f32 * 7.8 + 28.).clamp(72., 360.)
            })
            .collect();
        let gutter = 44.;
        let total: f32 = widths.iter().sum::<f32>() + gutter;

        let mut header = div()
            .flex()
            .h(px(28.))
            .bg(rgb(RAISED))
            .text_color(rgb(TEXT))
            .child(grid_cell(gutter).border_r_1().border_color(rgb(GRID_LINE)));
        for (column, (name, width)) in result.columns.iter().zip(&widths).enumerate() {
            let sorted = tab.sort.filter(|(c, _)| *c == column).map(|(_, asc)| asc);
            header = header.child(
                grid_cell(*width)
                    .id(("col", column))
                    .gap_1()
                    .border_r_1()
                    .border_color(rgb(ISLAND))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(icon(IconName::Columns3, 11., FAINT))
                    .child(name.clone())
                    .child(div().flex_1())
                    .children(sorted.map(|asc| {
                        icon(
                            if asc {
                                IconName::ArrowUp
                            } else {
                                IconName::ArrowDown
                            },
                            12.,
                            ACCENT,
                        )
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(tab) = this.tabs.get_mut(this.active) {
                            tab.sort = match tab.sort {
                                Some((c, true)) if c == column => Some((column, false)),
                                Some((c, false)) if c == column => None,
                                _ => Some((column, true)),
                            };
                        }
                        cx.notify();
                    })),
            );
        }

        let mut grid = div()
            .w(px(total))
            .font_family(MONO_FONT)
            .text_xs()
            .child(header);
        let loaded = result.rows.len();
        let mut indices = tab.order();
        if let Some(data) = &tab.data {
            indices.extend(loaded..loaded + data.added.len());
        }
        for (position, row_index) in indices.into_iter().enumerate() {
            let empty = Vec::new();
            let row: &Vec<String> = if row_index < loaded {
                &result.rows[row_index]
            } else {
                tab.data
                    .as_ref()
                    .and_then(|d| d.added.get(row_index - loaded))
                    .unwrap_or(&empty)
            };
            let selected = tab.selected_row == Some(row_index);
            let is_deleted = tab
                .data
                .as_ref()
                .is_some_and(|d| d.deleted.contains(&row_index));
            let is_added = row_index >= loaded;
            let mut line = div()
                .id(("row", row_index))
                .flex()
                .h(px(26.))
                .border_b_1()
                .border_color(rgb(GRID_LINE))
                .when(is_added, |d| d.bg(rgb(0x1f3326)))
                .when(is_deleted, |d| d.bg(rgb(0x3a2326)).opacity(0.7))
                .when(selected, |d| d.bg(rgb(SELECTED)))
                .when(!selected && !is_added && !is_deleted, |d| {
                    d.hover(|s| s.bg(rgb(0x26282c)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(tab) = this.tabs.get_mut(this.active) {
                        tab.selected_row = Some(row_index);
                    }
                    cx.notify();
                }))
                .child(
                    grid_cell(gutter)
                        .justify_end()
                        .text_color(rgb(FAINT))
                        .border_r_1()
                        .border_color(rgb(GRID_LINE))
                        .child((position + 1).to_string()),
                );
            for (column, (original, width)) in row.iter().zip(&widths).enumerate() {
                let edited = tab
                    .data
                    .as_ref()
                    .and_then(|d| d.edits.get(&(row_index, column)));
                let value = edited.unwrap_or(original);
                let editing_here = tab
                    .data
                    .as_ref()
                    .is_some_and(|d| d.editing == Some((row_index, column)));
                let can_edit = tab.data.is_some();
                if editing_here {
                    line = line.child(
                        grid_cell(*width)
                            .border_r_1()
                            .border_color(rgb(ACCENT))
                            .px_0()
                            .child(Input::new(&tab.data.as_ref().unwrap().cell).appearance(false)),
                    );
                    continue;
                }
                let cell = grid_cell(*width)
                    .id(("cell", row_index * 4096 + column))
                    .when(edited.is_some(), |d| d.bg(rgb(0x2b3a2b)))
                    .when(can_edit, |d| {
                        d.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                this.commit_active_cell(cx);
                                this.start_edit(row_index, column, window, cx);
                            }
                        }))
                    })
                    .border_r_1()
                    .border_color(rgb(GRID_LINE))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if let Some(tab) = this.tabs.get_mut(this.active) {
                                tab.selected_row = Some(row_index);
                            }
                            let items = vec![
                                MenuItem::new("Copy Value", Act::CopyCell(row_index, column))
                                    .icon(IconName::Copy),
                                MenuItem::new("Copy Row", Act::CopyRow(row_index, false)),
                                MenuItem::new("Copy Row as CSV", Act::CopyRow(row_index, true)),
                            ];
                            this.open_menu(event.position, items, cx);
                        }),
                    );
                line = line.child(if value == "NULL" {
                    cell.italic().text_color(rgb(FAINT)).child("<null>")
                } else if value.parse::<f64>().is_ok() {
                    cell.justify_end()
                        .text_color(rgb(0x2aacb8))
                        .child(value.clone())
                } else {
                    cell.text_color(rgb(TEXT)).child(value.clone())
                });
            }
            grid = grid.child(line);
        }
        if result.rows.is_empty() {
            grid = grid.child(
                div()
                    .p_4()
                    .text_color(rgb(FAINT))
                    .child("Query completed. No rows matched."),
            );
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(filters)
            .child(toolbar)
            .child(area.child(grid))
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut crumbs = div()
            .flex()
            .items_center()
            .gap_1()
            .child(icon(IconName::Folder, 12., MUTED))
            .child("default");
        let tab = self.tabs.get(self.active);
        if let Some(tab) = tab {
            let source = self
                .source(tab.source)
                .map(|s| s.cfg.name.clone())
                .unwrap_or_default();
            crumbs = crumbs
                .child(icon(IconName::ChevronRight, 11., FAINT))
                .child(source);
            let schema = self.tab_schema(tab);
            if !schema.is_empty() {
                crumbs = crumbs
                    .child(icon(IconName::ChevronRight, 11., FAINT))
                    .child(schema);
            }
            crumbs = crumbs
                .child(icon(IconName::ChevronRight, 11., FAINT))
                .child(tab.file_name());
        }
        let detail = tab
            .and_then(|t| t.result.as_ref())
            .map(|r| {
                format!(
                    "{} rows · {:.1} ms",
                    r.rows.len(),
                    r.elapsed.as_secs_f64() * 1000.
                )
            })
            .unwrap_or_default();
        div()
            .h(px(28.))
            .flex_shrink_0()
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .bg(rgb(FRAME))
            .text_xs()
            .text_color(rgb(MUTED))
            .child(crumbs)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(detail)
                    .child(
                        tab.map(|t| self.source_kind(t.source).label())
                            .unwrap_or("SQLite"),
                    )
                    .child("UTF-8")
                    .child(
                        div()
                            .id("bell")
                            .relative()
                            .size(px(20.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgb(HOVER)))
                            .tooltip(|window, cx| Tooltip::new("Notifications").build(window, cx))
                            .on_click(Self::on_act(cx, Act::OpenNotifications))
                            .child(icon(
                                IconName::Bell,
                                13.,
                                if self.unread { TEXT } else { MUTED },
                            ))
                            .when(self.unread, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(2.))
                                        .right(px(2.))
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(rgb(ACCENT)),
                                )
                            }),
                    ),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let center = match self.tabs.get(self.active) {
            None => island()
                .flex_1()
                .min_w_0()
                .child(self.welcome(cx))
                .into_any_element(),
            Some(tab) => island()
                .flex_1()
                .min_w_0()
                .child(self.tab_bar(cx))
                .child(self.editor_toolbar(tab, cx))
                .when(tab.data.is_none(), |d| {
                    d.child(
                        div().flex_1().min_h_0().overflow_hidden().child(
                            Editor::new(&tab.editor)
                                .h_full()
                                .bordered(false)
                                .readonly(tab.kind == TabKind::Ddl)
                                .aria_label("SQL editor"),
                        ),
                    )
                    .when(self.show_results && tab.kind != TabKind::Ddl, |d| {
                        d.child(self.results(tab, cx))
                    })
                })
                .when(tab.data.is_some(), |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(self.grid(tab, cx)),
                    )
                })
                .into_any_element(),
        };
        let overlay = if self.menu.is_some() || self.modal.is_some() || self.toast.is_some() {
            Some(self.overlay(window, cx))
        } else {
            None
        };

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(FRAME))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .font_family(UI_FONT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &RunQuery, _, cx| this.run_active(cx)))
            .on_action(cx.listener(|this, _: &NewConsole, window, cx| {
                this.new_console(None, None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if let Some(id) = this.tabs.get(this.active).map(|t| t.id) {
                    this.close_tab(id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleExplorer, window, cx| {
                this.do_act(Act::ToggleExplorer, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SearchEverywhere, window, cx| {
                this.do_act(Act::OpenSearch, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.do_act(Act::OpenSettings, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RefreshSelected, window, cx| {
                this.do_act(Act::RefreshSelected, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenProperties, window, cx| {
                this.do_act(Act::OpenProperties, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                if this.menu.is_some() || this.modal.is_some() {
                    this.close_overlay(window, cx);
                } else {
                    this.cancel_edit(cx);
                }
            }))
            .child(self.title_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(6.))
                    .px(px(6.))
                    .when(self.show_explorer, |d| d.child(self.explorer(cx)))
                    .child(center)
                    .when(self.show_files, |d| d.child(self.files(cx))),
            )
            .child(self.status_bar(cx))
            .children(overlay)
    }
}

// ---- helpers ------------------------------------------------------------------------------

fn csv_of(tab: &QueryTab) -> Option<String> {
    let result = tab.result.as_ref()?;
    let order = tab.order();
    Some(db::rows_csv(
        &result.columns,
        order.into_iter().map(|i| &result.rows[i]),
    ))
}

fn tab_icon(kind: TabKind) -> IconName {
    match kind {
        TabKind::Console => IconName::SquareTerminal,
        TabKind::Table => IconName::Table2,
        TabKind::Ddl => IconName::CodeXml,
    }
}

fn tab_icon_color(kind: TabKind) -> u32 {
    match kind {
        TabKind::Console => DB_ICON,
        TabKind::Table => TABLE_ICON,
        TabKind::Ddl => 0xcf8e6d,
    }
}

/// Tree keys of a schema folder, its `tables` folder and its `views` folder.
pub fn schema_keys(id: u64, schema: &str) -> [String; 3] {
    [
        format!("ds:{id}/s:{schema}"),
        format!("ds:{id}/s:{schema}/tables"),
        format!("ds:{id}/s:{schema}/views"),
    ]
}
