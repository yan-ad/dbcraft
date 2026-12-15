use crate::theme::*;
use dbcraft::db::{self, QueryResult, TableInfo};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon,
        input::{Editor, EditorState},
        tooltip::Tooltip,
    },
    prelude::*,
    *,
};
use std::collections::HashSet;

actions!(dbcraft, [RunQuery, NewConsole, CloseTab, ToggleExplorer, Quit]);

const TITLE_BAR_HEIGHT: f32 = 40.;
const DEMO: &str = "demo";
const MAIN: &str = "demo/main";
const TABLES: &str = "demo/main/tables";

#[derive(Clone, Copy, PartialEq)]
enum TabKind {
    Console,
    Table,
    Ddl,
}

#[derive(Clone, Copy, PartialEq)]
enum ResultView {
    Output,
    Grid,
}

struct LogLine {
    ok: bool,
    sql: String,
    message: String,
}

struct QueryTab {
    id: usize,
    title: String,
    kind: TabKind,
    editor: Entity<EditorState>,
    result: Option<QueryResult>,
    log: Vec<LogLine>,
    view: ResultView,
    selected_row: Option<usize>,
    running: bool,
}

pub struct Workspace {
    tabs: Vec<QueryTab>,
    active: usize,
    next_tab_id: usize,
    console_count: usize,
    schema: Vec<TableInfo>,
    schema_error: Option<String>,
    expanded: HashSet<String>,
    selected_node: Option<String>,
    show_explorer: bool,
    show_files: bool,
    show_results: bool,
    scratches_open: bool,
    copied: bool,
    focus: FocusHandle,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut workspace = Self {
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 0,
            console_count: 0,
            schema: Vec::new(),
            schema_error: None,
            expanded: [DEMO, MAIN, TABLES].into_iter().map(String::from).collect(),
            selected_node: None,
            show_explorer: true,
            show_files: true,
            show_results: true,
            scratches_open: true,
            copied: false,
            focus,
        };
        workspace.load_schema(cx);
        workspace.new_console(Some(db::DEFAULT_SQL), window, cx);
        workspace
    }

    // ---- state changes -------------------------------------------------

    fn load_schema(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async { db::schema() });
        cx.spawn(async move |this, cx| {
            let schema = task.await;
            let _ = this.update(cx, |this, cx| {
                match schema {
                    Ok(schema) => {
                        this.schema = schema;
                        this.schema_error = None;
                    }
                    Err(error) => this.schema_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn push_tab(&mut self, title: String, kind: TabKind, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
        let sql = sql.to_owned();
        let editor = cx.new(|cx| EditorState::new(window, cx).language("sql").default_value(sql));
        self.tabs.push(QueryTab {
            id: self.next_tab_id,
            title,
            kind,
            editor,
            result: None,
            log: Vec::new(),
            view: ResultView::Grid,
            selected_row: None,
            running: false,
        });
        self.next_tab_id += 1;
        self.active = self.tabs.len() - 1;
        self.copied = false;
        cx.notify();
    }

    fn new_console(&mut self, sql: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.console_count += 1;
        let title = match self.console_count {
            1 => "console".to_owned(),
            n => format!("console_{}", n - 1),
        };
        let run = sql.is_some();
        self.push_tab(title, TabKind::Console, sql.unwrap_or("SELECT 1;"), window, cx);
        if run {
            self.run_query(cx);
        }
    }

    fn open_table(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|t| t.kind == TabKind::Table && t.title == name) {
            self.activate(index, cx);
            return;
        }
        self.push_tab(name.to_owned(), TabKind::Table, &format!("SELECT *\nFROM {name};"), window, cx);
        self.run_query(cx);
    }

    fn open_ddl(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("{name} [DDL]");
        if let Some(index) = self.tabs.iter().position(|t| t.title == title) {
            self.activate(index, cx);
            return;
        }
        let Some(ddl) = self.schema.iter().find(|t| t.name == name).map(|t| t.ddl.clone()) else { return };
        self.push_tab(title, TabKind::Ddl, &ddl, window, cx);
    }

    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        self.active = index;
        self.copied = false;
        cx.notify();
    }

    fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.copied = false;
        cx.notify();
    }

    fn run_query(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if tab.running || tab.kind == TabKind::Ddl {
            return;
        }
        let sql = tab.editor.read(cx).value().to_string();
        let id = tab.id;
        tab.running = true;
        tab.selected_row = None;
        self.show_results = true;
        self.copied = false;
        cx.notify();
        let task = {
            let sql = sql.clone();
            cx.background_executor().spawn(async move { db::query(&sql) })
        };
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id) else { return };
                tab.running = false;
                let sql = sql.trim().lines().next().unwrap_or_default().to_owned();
                match result {
                    Ok(result) => {
                        tab.log.push(LogLine {
                            ok: true,
                            sql,
                            message: format!(
                                "{} row{} retrieved starting from 1 in {:.0} ms{}",
                                result.rows.len(),
                                if result.rows.len() == 1 { "" } else { "s" },
                                (result.elapsed.as_secs_f64() * 1000.).max(1.),
                                if result.truncated { " (limited to 500)" } else { "" },
                            ),
                        });
                        tab.result = Some(result);
                        tab.view = ResultView::Grid;
                    }
                    Err(error) => {
                        tab.log.push(LogLine { ok: false, sql, message: error });
                        tab.view = ResultView::Output;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_node(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_owned());
        }
        self.selected_node = Some(key.to_owned());
        cx.notify();
    }

    fn selected_table(&self) -> Option<String> {
        let node = self.selected_node.as_deref()?;
        let name = node.strip_prefix("table:")?;
        Some(name.split('/').next().unwrap_or(name).to_owned())
    }

    // ---- title bar ------------------------------------------------------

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
                    .child(icon(IconName::ChevronDown, 12., MUTED)),
            )
            .child(
                chip("vcs")
                    .child(icon(IconName::GitBranch, 14., MUTED))
                    .child("Version Control")
                    .child(icon(IconName::ChevronDown, 12., MUTED)),
            );

        let center = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                tool_button("tb-explorer", IconName::Database, "Database Explorer  ⌘1", self.show_explorer)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_explorer = !this.show_explorer;
                        cx.notify();
                    })),
            )
            .child(
                tool_button("tb-results", IconName::Table2, "Results", self.show_results).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.show_results = !this.show_results;
                        cx.notify();
                    }),
                ),
            )
            .child(
                tool_button("tb-files", IconName::Folder, "Files", self.show_files).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.show_files = !this.show_files;
                        cx.notify();
                    },
                )),
            )
            .child(
                tool_button("tb-console", IconName::SquareTerminal, "New Query Console  ⌘T", false)
                    .on_click(cx.listener(|this, _, window, cx| this.new_console(None, window, cx))),
            )
            .child(tool_button("tb-more", IconName::Ellipsis, "More", false));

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
                    .on_click(cx.listener(|this, _, window, cx| this.new_console(None, window, cx))),
            )
            .child(div().w(px(1.)).h(px(16.)).mx_1().bg(rgb(BORDER)))
            .child(tool_button("search", IconName::Search, "Search Everywhere", false))
            .child(tool_button("settings", IconName::Settings, "Settings", false));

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

    // ---- database explorer ---------------------------------------------

    fn explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_table = self.selected_table();
        let toolbar = div()
            .h(px(34.))
            .px_2()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                tool_button("ex-new", IconName::Plus, "New Query Console", false)
                    .on_click(cx.listener(|this, _, window, cx| this.new_console(None, window, cx))),
            )
            .child(
                tool_button("ex-refresh", IconName::RefreshCw, "Refresh", false)
                    .on_click(cx.listener(|this, _, _, cx| this.load_schema(cx))),
            )
            .child(separator())
            .child(
                tool_button("ex-console", IconName::SquareTerminal, "Jump to Query Console", false)
                    .on_click(cx.listener(|this, _, window, cx| this.new_console(None, window, cx))),
            )
            .child({
                let table = selected_table.clone();
                tool_button("ex-data", IconName::Table2, "Open Table Data", false)
                    .when(table.is_none(), |b| b.opacity(0.4))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(table) = &table {
                            this.open_table(table, window, cx);
                        }
                    }))
            })
            .child({
                let table = selected_table.clone();
                text_button("ex-ddl", "DDL", "Open DDL")
                    .when(table.is_none(), |b| b.opacity(0.4))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(table) = &table {
                            this.open_ddl(table, window, cx);
                        }
                    }))
            })
            .child(separator())
            .child(tool_button("ex-view", IconName::Eye, "View Options", false));

        let mut tree = div().id("db-tree").flex_1().min_h_0().overflow_y_scroll().py_1().flex().flex_col();
        let sel = |key: &str| self.selected_node.as_deref() == Some(key);
        let open = |key: &str| self.expanded.contains(key);

        tree = tree.child(
            tree_row("n-demo", 0, Some(open(DEMO)), icon(IconName::Database, 15., DB_ICON), "Demo", sel(DEMO))
                .child(badge("1 of 1"))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_node(DEMO, cx))),
        );
        if open(DEMO) {
            tree = tree.child(
                tree_row("n-main", 1, Some(open(MAIN)), icon(IconName::Layers, 14., MUTED), "main", sel(MAIN))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_node(MAIN, cx))),
            );
        }
        if open(DEMO) && open(MAIN) {
            tree = tree.child(
                tree_row("n-tables", 2, Some(open(TABLES)), icon(IconName::Folder, 14., FOLDER_ICON), "tables", sel(TABLES))
                    .child(hint(self.schema.len().to_string()))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_node(TABLES, cx))),
            );
            if let Some(error) = &self.schema_error {
                tree = tree.child(div().pl(px(64.)).py_1().text_xs().text_color(rgb(ERROR)).child(error.clone()));
            }
        }
        if open(DEMO) && open(MAIN) && open(TABLES) {
            for table in &self.schema {
                let key = format!("table:{}", table.name);
                let name = table.name.clone();
                tree = tree.child(
                    tree_row(
                        SharedString::from(format!("n-{key}")),
                        3,
                        Some(open(&key)),
                        icon(IconName::Table2, 14., TABLE_ICON),
                        table.name.clone(),
                        sel(&key),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() >= 2 {
                            this.selected_node = Some(format!("table:{name}"));
                            this.open_table(&name, window, cx);
                        } else {
                            this.toggle_node(&format!("table:{name}"), cx);
                        }
                    })),
                );
                if open(&key) {
                    for column in &table.columns {
                        let col_key = format!("{key}/{}", column.name);
                        let (glyph, color) = if column.primary_key {
                            (IconName::KeyRound, KEY_ICON)
                        } else {
                            (IconName::Columns3, MUTED)
                        };
                        let ty = if column.not_null && !column.primary_key {
                            format!("{} not null", column.ty)
                        } else {
                            column.ty.clone()
                        };
                        tree = tree.child(
                            tree_row(
                                SharedString::from(format!("n-{col_key}")),
                                4,
                                None,
                                icon(glyph, 13., color),
                                column.name.clone(),
                                sel(&col_key),
                            )
                            .child(hint(ty))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_node = Some(col_key.clone());
                                cx.notify();
                            })),
                        );
                    }
                }
            }
        }

        island()
            .w(px(300.))
            .flex_shrink_0()
            .child(island_header("Database Explorer"))
            .child(toolbar)
            .child(tree)
    }

    // ---- files panel ------------------------------------------------------

    fn files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tree = div().id("files-tree").flex_1().min_h_0().overflow_y_scroll().py_1().flex().flex_col();
        tree = tree.child(
            tree_row("f-root", 0, Some(true), icon(IconName::Folder, 14., FOLDER_ICON), "default", false)
                .child(hint("~/DBCraftProjects/default".into())),
        );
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
        if self.scratches_open {
            for (index, tab) in self.tabs.iter().enumerate() {
                tree = tree.child(
                    tree_row(
                        SharedString::from(format!("f-tab-{}", tab.id)),
                        2,
                        None,
                        icon(tab_icon(tab.kind), 13., tab_icon_color(tab.kind)),
                        file_name(tab),
                        index == self.active,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(index, cx))),
                );
            }
        }
        island()
            .w(px(280.))
            .flex_shrink_0()
            .child(
                div()
                    .h(px(38.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Files")
                    .child(icon(IconName::ChevronDown, 12., MUTED)),
            )
            .child(tree)
    }

    // ---- center: welcome / editor / results --------------------------------

    fn welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = div()
            .flex()
            .gap_3()
            .child(
                welcome_button("w-console", IconName::SquareTerminal, "New Query Console", true)
                    .on_click(cx.listener(|this, _, window, cx| this.new_console(None, window, cx))),
            )
            .child(
                welcome_button("w-browse", IconName::Database, "Browse Demo Data", false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_table("customers", window, cx))),
            )
            .child(
                welcome_button("w-help", IconName::BookOpen, "Online Help", false)
                    .on_click(|_, _, cx| cx.open_url("https://www.sqlite.org/lang.html")),
            );
        let shortcut = |label: &'static str, keys: &'static str| {
            div()
                .flex()
                .gap_3()
                .child(div().w(px(160.)).flex().justify_end().text_color(rgb(MUTED)).child(label))
                .child(div().text_color(rgb(DB_ICON)).child(keys))
        };
        let footer = div()
            .flex()
            .gap_6()
            .text_color(rgb(MUTED))
            .child(footer_item(IconName::Plug, "Plugins"))
            .child(footer_item(IconName::Moon, "Theme: Islands Dark"))
            .child(footer_item(IconName::Keyboard, "Keymap: macOS"))
            .child(footer_item(IconName::Globe, "DBCraft on GitHub"));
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
                div()
                    .id(SharedString::from(format!("tab-{}", tab.id)))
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
                    .child(icon(tab_icon(tab.kind), 14., tab_icon_color(tab.kind)))
                    .child(tab.title.clone())
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{}", tab.id)))
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .invisible()
                            .when(active, |d| d.visible())
                            .group_hover("tab", |s| s.visible())
                            .hover(|s| s.bg(rgb(HOVER)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(index, cx);
                            }))
                            .child(icon(IconName::X, 12., MUTED)),
                    )
            }))
    }

    fn editor_toolbar(&self, tab: &QueryTab, cx: &mut Context<Self>) -> impl IntoElement {
        let runnable = tab.kind != TabKind::Ddl;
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
            .on_click(cx.listener(|this, _, _, cx| this.run_query(cx)))
            .child(icon(IconName::Play, 15., RUN))
            .when(tab.running, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Running…")));
        div()
            .h(px(36.))
            .flex_shrink_0()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .child(run)
            .child(separator())
            .child(div().px_2().text_xs().text_color(rgb(MUTED)).child("Tx: Auto"))
            .child(separator())
            .child(div().px_2().text_xs().text_color(rgb(MUTED)).child("Playground"))
            .child(div().flex_1())
            .child(
                chip("schema-select")
                    .text_xs()
                    .child(icon(IconName::Database, 13., DB_ICON))
                    .child(if runnable { "Demo.main" } else { "read-only DDL" })
                    .child(icon(IconName::ChevronDown, 11., MUTED)),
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
            .child(div().px_2().font_weight(FontWeight::SEMIBOLD).child("Services"))
            .child(view_tab("rv-output", "Output".into(), IconName::ListTree, ResultView::Output))
            .child(view_tab(
                "rv-grid",
                format!("{} [Result]", tab.title),
                IconName::Table2,
                ResultView::Grid,
            ))
            .child(div().flex_1())
            .child(
                tool_button("hide-results", IconName::Minus, "Hide", false).on_click(cx.listener(|this, _, _, cx| {
                    this.show_results = false;
                    cx.notify();
                })),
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
            log = log.child(div().text_color(rgb(FAINT)).child("No statements executed yet."));
        }
        for line in &tab.log {
            log = log
                .child(div().text_color(rgb(MUTED)).child(format!("{}> {}", tab.title, line.sql)))
                .child(
                    div()
                        .pb_2()
                        .text_color(rgb(if line.ok { TEXT } else { ERROR }))
                        .child(if line.ok { line.message.clone() } else { format!("[SQLITE_ERROR] {}", line.message) }),
                );
        }
        log
    }

    fn grid(&self, tab: &QueryTab, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = match (&tab.result, tab.running) {
            (_, true) => "Executing…".to_owned(),
            (Some(r), _) => format!("{} row{}", r.rows.len(), if r.rows.len() == 1 { "" } else { "s" }),
            (None, _) => "No result".to_owned(),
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
                tool_button("grid-reload", IconName::RefreshCw, "Reload Page", false)
                    .on_click(cx.listener(|this, _, _, cx| this.run_query(cx))),
            )
            .child(div().flex_1())
            .child(
                chip("copy-csv")
                    .text_xs()
                    .when(tab.result.is_none(), |d| d.opacity(0.4))
                    .child(icon(IconName::Copy, 13., MUTED))
                    .child(if self.copied { "Copied" } else { "CSV" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(result) = this.tabs.get(this.active).and_then(|t| t.result.as_ref()) {
                            cx.write_to_clipboard(ClipboardItem::new_string(result.csv()));
                            this.copied = true;
                            cx.notify();
                        }
                    })),
            );

        let mut area = div().id("grid").flex_1().min_h_0().overflow_scroll();
        let Some(result) = &tab.result else {
            return div().flex_1().min_h_0().flex().flex_col().child(toolbar).child(
                area.p_4()
                    .text_color(rgb(FAINT))
                    .child(if tab.running { "Running query…" } else { "Run a statement to see its result  ⌘↵" }),
            );
        };

        let widths: Vec<f32> = result
            .columns
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let longest = result.rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
                (longest.max(name.chars().count() + 2) as f32 * 7.8 + 28.).clamp(72., 360.)
            })
            .collect();
        let gutter = 44.;
        let total: f32 = widths.iter().sum::<f32>() + gutter;

        let mut header = div()
            .flex()
            .h(px(28.))
            .bg(rgb(RAISED))
            .text_color(rgb(TEXT))
            .child(grid_cell(div(), gutter).border_r_1().border_color(rgb(GRID_LINE)));
        for (name, width) in result.columns.iter().zip(&widths) {
            header = header.child(
                grid_cell(div(), *width)
                    .gap_1()
                    .border_r_1()
                    .border_color(rgb(ISLAND))
                    .child(icon(IconName::Columns3, 11., FAINT))
                    .child(name.clone()),
            );
        }

        let mut grid = div().w(px(total)).font_family(MONO_FONT).text_xs().child(header);
        for (row_index, row) in result.rows.iter().enumerate() {
            let selected = tab.selected_row == Some(row_index);
            let mut line = div()
                .id(("row", row_index))
                .flex()
                .h(px(26.))
                .border_b_1()
                .border_color(rgb(GRID_LINE))
                .when(selected, |d| d.bg(rgb(SELECTED)))
                .when(!selected, |d| d.hover(|s| s.bg(rgb(0x26282c))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(tab) = this.tabs.get_mut(this.active) {
                        tab.selected_row = Some(row_index);
                    }
                    cx.notify();
                }))
                .child(
                    grid_cell(div(), gutter)
                        .justify_end()
                        .text_color(rgb(FAINT))
                        .border_r_1()
                        .border_color(rgb(GRID_LINE))
                        .child((row_index + 1).to_string()),
                );
            for (value, width) in row.iter().zip(&widths) {
                let cell = grid_cell(div(), *width).border_r_1().border_color(rgb(GRID_LINE));
                line = line.child(if value == "NULL" {
                    cell.italic().text_color(rgb(FAINT)).child("<null>")
                } else if value.parse::<f64>().is_ok() {
                    cell.justify_end().text_color(rgb(0x2aacb8)).child(value.clone())
                } else {
                    cell.text_color(rgb(TEXT)).child(value.clone())
                });
            }
            grid = grid.child(line);
        }
        if result.rows.is_empty() {
            grid = grid.child(div().p_4().text_color(rgb(FAINT)).child("Query completed. No rows matched."));
        }
        area = area.child(grid);
        div().flex_1().min_h_0().flex().flex_col().child(toolbar).child(area)
    }

    fn status_bar(&self) -> impl IntoElement {
        let mut crumbs = div()
            .flex()
            .items_center()
            .gap_1()
            .child(icon(IconName::Folder, 12., MUTED))
            .child("default");
        if let Some(tab) = self.tabs.get(self.active) {
            crumbs = crumbs
                .child(icon(IconName::ChevronRight, 11., FAINT))
                .child("Demo")
                .child(icon(IconName::ChevronRight, 11., FAINT))
                .child("main")
                .child(icon(IconName::ChevronRight, 11., FAINT))
                .child(file_name(tab));
        }
        let detail = self
            .tabs
            .get(self.active)
            .and_then(|t| t.result.as_ref())
            .map(|r| format!("{} rows · {:.1} ms", r.rows.len(), r.elapsed.as_secs_f64() * 1000.))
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
                    .child("SQLite")
                    .child("UTF-8")
                    .child(icon(IconName::Bell, 13., MUTED)),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let center = match self.tabs.get(self.active) {
            None => island().flex_1().min_w_0().child(self.welcome(cx)).into_any_element(),
            Some(tab) => island()
                .flex_1()
                .min_w_0()
                .child(self.tab_bar(cx))
                .child(self.editor_toolbar(tab, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(Editor::new(&tab.editor).h_full().bordered(false).aria_label("SQL editor")),
                )
                .when(self.show_results && tab.kind != TabKind::Ddl, |d| d.child(self.results(tab, cx)))
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(FRAME))
            .text_color(rgb(TEXT))
            .text_size(px(13.))
            .font_family(UI_FONT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &RunQuery, _, cx| this.run_query(cx)))
            .on_action(cx.listener(|this, _: &NewConsole, window, cx| this.new_console(None, window, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_tab(this.active, cx)))
            .on_action(cx.listener(|this, _: &ToggleExplorer, _, cx| {
                this.show_explorer = !this.show_explorer;
                cx.notify();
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
            .child(self.status_bar())
    }
}

// ---- small building blocks ------------------------------------------------

fn icon(name: IconName, size: f32, color: u32) -> Icon {
    Icon::new(name).size(px(size)).text_color(rgb(color))
}

fn island() -> Div {
    div().h_full().flex().flex_col().bg(rgb(ISLAND)).rounded(px(10.)).overflow_hidden()
}

fn island_header(title: &'static str) -> impl IntoElement {
    div().h(px(38.)).flex_shrink_0().px_3().flex().items_center().font_weight(FontWeight::SEMIBOLD).child(title)
}

fn separator() -> impl IntoElement {
    div().w(px(1.)).h(px(16.)).mx(px(3.)).bg(rgb(BORDER))
}

/// Text plus icons with a hover background, as in the title bar widgets.
fn chip(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px_2()
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(6.))
        .hover(|s| s.bg(rgb(HOVER)))
}

fn tool_button(id: &'static str, glyph: IconName, tip: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .flex_shrink_0()
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .when(active, |d| d.bg(rgb(0x393b40)))
        .when(!active, |d| d.hover(|s| s.bg(rgb(HOVER))))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .child(icon(glyph, 16., if active { TEXT } else { MUTED }))
}

fn text_button(id: &'static str, label: &'static str, tip: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(6.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .hover(|s| s.bg(rgb(HOVER)))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .child(label)
}

fn tree_row(
    id: impl Into<ElementId>,
    depth: usize,
    expanded: Option<bool>,
    glyph: Icon,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let chevron = div().w(px(14.)).flex_shrink_0().flex().justify_center().children(expanded.map(|open| {
        icon(if open { IconName::ChevronDown } else { IconName::ChevronRight }, 12., MUTED)
    }));
    div()
        .id(id)
        .h(px(26.))
        .mx(px(6.))
        .pl(px(6. + depth as f32 * 16.))
        .pr_2()
        .rounded(px(6.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .whitespace_nowrap()
        .when(selected, |d| d.bg(rgb(SELECTED)))
        .when(!selected, |d| d.hover(|s| s.bg(rgb(HOVER))))
        .child(chevron)
        .child(glyph)
        .child(label.into())
}

fn hint(text: String) -> impl IntoElement {
    div().text_color(rgb(FAINT)).overflow_hidden().text_ellipsis().child(text)
}

fn badge(text: &'static str) -> impl IntoElement {
    div()
        .px(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(11.))
        .text_color(rgb(FAINT))
        .child(text)
}

fn welcome_button(id: &'static str, glyph: IconName, label: &'static str, focused: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(44.))
        .px_4()
        .rounded(px(8.))
        .flex()
        .items_center()
        .gap_2()
        .bg(rgb(RAISED))
        .border_2()
        .border_color(if focused { rgb(ACCENT) } else { rgb(RAISED) })
        .hover(|s| s.bg(rgb(HOVER)))
        .child(icon(glyph, 16., TEXT))
        .child(label)
}

fn footer_item(glyph: IconName, label: &'static str) -> impl IntoElement {
    div().flex().items_center().gap_1().child(icon(glyph, 13., MUTED)).child(label)
}

fn grid_cell(cell: Div, width: f32) -> Div {
    cell.w(px(width))
        .flex_shrink_0()
        .h_full()
        .px_2()
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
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

fn file_name(tab: &QueryTab) -> String {
    match tab.kind {
        TabKind::Console => format!("{}.sql", tab.title),
        _ => tab.title.clone(),
    }
}
