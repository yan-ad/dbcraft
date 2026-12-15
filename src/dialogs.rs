//! Menus, modal dialogs and toasts layered over the workspace.

use crate::{
    theme::*,
    ui::*,
    workspace::{Act, DsForm, Menu, MenuItem, Modal, SearchState, Workspace, quote_ident},
};
use dbcraft::db::{self, DataSource, ObjectKind};
use gpui_kit::{
    assets::IconName,
    component::{
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
    },
    prelude::*,
    *,
};

const POPUP_BG: u32 = 0x2b2d30;
const POPUP_BORDER: u32 = 0x43454a;

pub struct Hit {
    pub label: String,
    pub detail: String,
    pub icon: IconName,
    pub color: u32,
    pub act: Act,
}

impl Workspace {
    // ---- data source dialog -------------------------------------------------------

    pub fn open_ds_form(
        &mut self,
        editing: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = editing
            .and_then(|id| self.source(id))
            .map(|s| s.cfg.clone());
        let name = existing
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| {
                let taken = self
                    .sources
                    .iter()
                    .filter(|s| s.cfg.name.starts_with("SQLite"))
                    .count();
                if taken == 0 {
                    "SQLite".into()
                } else {
                    format!("SQLite {}", taken + 1)
                }
            });
        let path = existing
            .as_ref()
            .and_then(|c| c.path.clone())
            .unwrap_or_default();
        let builtin = existing.as_ref().is_some_and(|c| c.path.is_none());
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Name")
                .default_value(name)
        });
        let path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(if builtin {
                    "Built-in demo database"
                } else {
                    "/path/to/database.db  (or :memory:)"
                })
                .default_value(path)
        });
        for input in [&name_input, &path_input] {
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.apply_ds_form(true, window, cx);
                }
            })
            .detach();
        }
        name_input.read(cx).focus_handle(cx).focus(window, cx);
        self.modal = Some(Modal::DataSource(DsForm {
            editing,
            name: name_input,
            path: path_input,
            read_only: existing.is_some_and(|c| c.read_only),
            testing: false,
            test: None,
        }));
        cx.notify();
    }

    fn form_values(&self, cx: &App) -> Option<(Option<u64>, String, String, bool)> {
        let Some(Modal::DataSource(form)) = &self.modal else {
            return None;
        };
        Some((
            form.editing,
            form.name.read(cx).value().trim().to_owned(),
            form.path.read(cx).value().trim().to_owned(),
            form.read_only,
        ))
    }

    fn set_form_message(&mut self, result: Option<Result<String, String>>, testing: bool) {
        if let Some(Modal::DataSource(form)) = &mut self.modal {
            form.test = result;
            form.testing = testing;
        }
    }

    pub fn apply_ds_form(&mut self, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((editing, name, path, read_only)) = self.form_values(cx) else {
            return;
        };
        let builtin = editing
            .and_then(|id| self.source(id))
            .is_some_and(|s| s.cfg.path.is_none());
        if name.is_empty() || (path.is_empty() && !builtin) {
            self.set_form_message(Some(Err("Name and file are required.".into())), false);
            cx.notify();
            return;
        }
        let path = if path.is_empty() { None } else { Some(path) };
        let id = match editing {
            Some(id) => {
                let Some(source) = self.sources.iter_mut().find(|s| s.cfg.id == id) else {
                    return;
                };
                let changed = source.cfg.path != path || source.cfg.read_only != read_only;
                source.cfg.name = name.clone();
                source.cfg.path = path;
                source.cfg.read_only = read_only;
                self.save_sources(cx);
                if changed {
                    self.connect(id, cx);
                }
                id
            }
            None => {
                let id = self.next_source_id;
                self.next_source_id += 1;
                let cfg = DataSource {
                    id,
                    name: name.clone(),
                    path,
                    read_only,
                };
                self.add_source(cfg, cx);
                id
            }
        };
        self.notify(
            if editing.is_some() {
                format!("Data source \"{name}\" updated")
            } else {
                format!("Data source \"{name}\" added")
            },
            false,
            cx,
        );
        if close {
            self.close_overlay(window, cx);
            self.do_act(Act::RevealSource(id), window, cx);
        } else if let Some(Modal::DataSource(form)) = &mut self.modal {
            form.editing = Some(id);
            cx.notify();
        }
    }

    pub fn test_ds_form(&mut self, cx: &mut Context<Self>) {
        let Some((editing, name, path, read_only)) = self.form_values(cx) else {
            return;
        };
        let builtin = editing
            .and_then(|id| self.source(id))
            .is_some_and(|s| s.cfg.path.is_none());
        if path.is_empty() && !builtin {
            self.set_form_message(Some(Err("Specify a file or :memory:.".into())), false);
            cx.notify();
            return;
        }
        let cfg = DataSource {
            id: 0,
            name,
            path: if path.is_empty() { None } else { Some(path) },
            read_only,
        };
        self.set_form_message(None, true);
        let task = cx
            .background_executor()
            .spawn(async move { db::test(&cfg) });
        cx.spawn(async move |this, cx| {
            let result = task.await.map(|report| {
                let mut text = format!(
                    "Succeeded. SQLite {} · {:.0} ms",
                    report.version,
                    (report.elapsed.as_secs_f64() * 1000.).max(1.)
                );
                if let Some(note) = report.note {
                    text = format!("{text} — {note}");
                }
                text
            });
            let _ = this.update(cx, |this, cx| {
                this.set_form_message(Some(result), false);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn browse_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select SQLite database".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(Modal::DataSource(form)) = &this.modal else {
                    return;
                };
                let value = path.to_string_lossy().into_owned();
                form.path
                    .update(cx, |input, cx| input.set_value(value, window, cx));
                this.set_form_message(None, false);
                cx.notify();
            });
        })
        .detach();
    }

    fn ds_dialog(&self, form: &DsForm, cx: &mut Context<Self>) -> AnyElement {
        let list_row = |id: usize, name: String, selected: bool| {
            div()
                .id(("dsl", id))
                .h(px(26.))
                .px_2()
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap_2()
                .when(selected, |d| d.bg(rgb(SELECTED)))
                .when(!selected, |d| d.hover(|s| s.bg(rgb(HOVER))))
                .child(icon(IconName::Database, 14., DB_ICON))
                .child(name)
        };
        let mut list = div().flex().flex_col().gap(px(2.)).p_2();
        for source in &self.sources {
            let id = source.cfg.id;
            list = list.child(
                list_row(
                    id as usize,
                    source.cfg.name.clone(),
                    form.editing == Some(id),
                )
                .on_click(Self::on_act(cx, Act::EditDataSource(id))),
            );
        }
        if form.editing.is_none() {
            list = list.child(list_row(usize::MAX, "New data source".into(), true));
        }
        let left = div()
            .w(px(200.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(POPUP_BORDER))
            .child(
                div()
                    .h(px(34.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        tool_button("dsl-add", IconName::Plus, "New Data Source", false)
                            .on_click(Self::on_act(cx, Act::NewDataSource)),
                    )
                    .child({
                        let removable = form.editing;
                        tool_button("dsl-remove", IconName::Minus, "Remove Data Source", false)
                            .when(removable.is_none(), |b| b.opacity(0.4))
                            .when_some(removable, |b, id| {
                                b.on_click(Self::on_act(cx, Act::RemoveDataSource(id)))
                            })
                    }),
            )
            .child(list);

        let status = match (&form.test, form.testing) {
            (_, true) => div().text_color(rgb(MUTED)).child("Testing connection…"),
            (Some(Ok(text)), _) => div()
                .flex()
                .gap_2()
                .items_center()
                .text_color(rgb(RUN))
                .child(icon(IconName::CircleCheck, 14., RUN))
                .child(text.clone()),
            (Some(Err(text)), _) => div()
                .flex()
                .gap_2()
                .items_center()
                .text_color(rgb(ERROR))
                .child(icon(IconName::CircleAlert, 14., ERROR))
                .child(text.clone()),
            (None, false) => div(),
        };
        let right = div()
            .flex_1()
            .min_w_0()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().flex().items_center().gap_2().child(field_label("Name:")).child(div().flex_1().child(Input::new(&form.name))))
            .child(
                div().flex().items_center().gap_2().child(field_label("Type:")).child(
                    div().flex().items_center().gap_2().text_color(rgb(TEXT)).child(icon(IconName::Database, 14., DB_ICON)).child("SQLite"),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field_label("File:"))
                    .child(div().flex_1().child(Input::new(&form.path)))
                    .child(
                        tool_button("ds-browse", IconName::FolderOpen, "Choose a database file", false)
                            .on_click(cx.listener(|this, _, window, cx| this.browse_path(window, cx))),
                    ),
            )
            .child(
                div().flex().gap_2().child(div().w(px(72.))).child(
                    Checkbox::new("ds-ro").label("Open file read-only").checked(form.read_only).on_click(
                        cx.listener(|this, checked: &bool, _, cx| {
                            if let Some(Modal::DataSource(form)) = &mut this.modal {
                                form.read_only = *checked;
                                form.test = None;
                            }
                            cx.notify();
                        }),
                    ),
                ),
            )
            .child(
                div().flex().gap_2().child(div().w(px(72.))).child(
                    div().flex_1().min_w_0().text_xs().text_color(rgb(FAINT)).child(
                        "Type a path, use ~/ for your home folder, or :memory: for a temporary database. A file that does not exist is created when you connect.",
                    ),
                ),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        dialog_button("ds-test", "Test Connection", false)
                            .on_click(cx.listener(|this, _, _, cx| this.test_ds_form(cx))),
                    )
                    .child(status),
            );

        div()
            .flex()
            .flex_col()
            .h(px(430.))
            .child(
                div()
                    .h(px(40.))
                    .px_4()
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .border_b_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child("Data Sources"),
            )
            .child(div().flex().flex_1().min_h_0().child(left).child(right))
            .child(
                div()
                    .h(px(52.))
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child(dialog_button("ds-cancel", "Cancel", false).on_click(
                        cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                    ))
                    .child(dialog_button("ds-apply", "Apply", false).on_click(
                        cx.listener(|this, _, window, cx| this.apply_ds_form(false, window, cx)),
                    ))
                    .child(dialog_button("ds-ok", "OK", true).on_click(
                        cx.listener(|this, _, window, cx| this.apply_ds_form(true, window, cx)),
                    )),
            )
            .into_any_element()
    }

    // ---- rename ------------------------------------------------------------------------

    pub fn open_rename(
        &mut self,
        source: u64,
        old: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("New name")
                .default_value(old.clone())
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.apply_rename(window, cx);
            }
        })
        .detach();
        self.modal = Some(Modal::Rename { source, old, input });
        cx.notify();
    }

    pub fn apply_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Rename { source, old, input }) = &self.modal else {
            return;
        };
        let (source, old) = (*source, old.clone());
        let new = input.read(cx).value().trim().to_owned();
        if new.is_empty() || new == old {
            self.close_overlay(window, cx);
            return;
        }
        self.close_overlay(window, cx);
        let sql = format!(
            "ALTER TABLE {} RENAME TO {}",
            quote_ident(&old),
            quote_ident(&new)
        );
        for tab in self
            .tabs
            .iter_mut()
            .filter(|t| t.source == source && t.title == old)
        {
            tab.title = new.clone();
        }
        self.exec_on_source(source, sql, format!("Renamed \"{old}\" to \"{new}\""), cx);
    }

    fn rename_dialog(
        &self,
        old: &str,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(40.))
                    .px_4()
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .border_b_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child(format!("Rename table \"{old}\"")),
            )
            .child(div().p_4().child(Input::new(input)))
            .child(
                div()
                    .h(px(52.))
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button("rename-cancel", "Cancel", false).on_click(
                        cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                    ))
                    .child(dialog_button("rename-ok", "OK", true).on_click(
                        cx.listener(|this, _, window, cx| this.apply_rename(window, cx)),
                    )),
            )
            .into_any_element()
    }

    // ---- search everywhere ----------------------------------------------------------

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search data sources, tables, columns, consoles and actions")
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if let Some(Modal::Search(search)) = &mut this.modal {
                        search.selected = 0;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.activate_hit(window, cx),
                _ => {}
            },
        )
        .detach();
        self.modal = Some(Modal::Search(SearchState { input, selected: 0 }));
        cx.notify();
    }

    pub fn search_hits(&self, query: &str) -> Vec<Hit> {
        let query = query.trim().to_lowercase();
        let matches = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let mut hits = Vec::new();
        let commands = [
            ("New Data Source", IconName::Database, Act::NewDataSource),
            (
                "New Query Console",
                IconName::SquareTerminal,
                Act::NewConsole(None),
            ),
            ("Settings", IconName::Settings, Act::OpenSettings),
            ("Keyboard Shortcuts", IconName::Keyboard, Act::OpenKeymap),
            (
                "Refresh All Data Sources",
                IconName::RefreshCw,
                Act::RefreshAll,
            ),
        ];
        for (label, glyph, act) in commands {
            if matches(label) {
                hits.push(Hit {
                    label: label.into(),
                    detail: "Action".into(),
                    icon: glyph,
                    color: MUTED,
                    act,
                });
            }
        }
        for source in &self.sources {
            if matches(&source.cfg.name) {
                hits.push(Hit {
                    label: source.cfg.name.clone(),
                    detail: format!("Data source · {}", source.cfg.location()),
                    icon: IconName::Database,
                    color: DB_ICON,
                    act: Act::RevealSource(source.cfg.id),
                });
            }
        }
        for tab in &self.tabs {
            if matches(&tab.title) {
                hits.push(Hit {
                    label: tab.file_name(),
                    detail: "Open tab".into(),
                    icon: IconName::SquareTerminal,
                    color: DB_ICON,
                    act: Act::GotoTab(tab.id),
                });
            }
        }
        for source in &self.sources {
            for table in &source.schema {
                if table.system && !self.settings.show_system_tables {
                    continue;
                }
                let kind = if table.kind == ObjectKind::View {
                    "View"
                } else {
                    "Table"
                };
                if matches(&table.name) {
                    hits.push(Hit {
                        label: table.name.clone(),
                        detail: format!("{kind} · {}", source.cfg.name),
                        icon: IconName::Table2,
                        color: TABLE_ICON,
                        act: Act::OpenTable(source.cfg.id, table.name.clone()),
                    });
                }
                if query.len() >= 2 {
                    for column in table.columns.iter().filter(|c| matches(&c.name)) {
                        hits.push(Hit {
                            label: format!("{}.{}", table.name, column.name),
                            detail: format!("Column · {} · {}", column.ty, source.cfg.name),
                            icon: if column.primary_key {
                                IconName::KeyRound
                            } else {
                                IconName::Columns3
                            },
                            color: if column.primary_key { KEY_ICON } else { MUTED },
                            act: Act::OpenTable(source.cfg.id, table.name.clone()),
                        });
                    }
                }
            }
        }
        hits.truncate(40);
        hits
    }

    fn move_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(Modal::Search(search)) = &self.modal else {
            return;
        };
        let count = self.search_hits(&search.input.read(cx).value()).len();
        if let Some(Modal::Search(search)) = &mut self.modal {
            search.selected =
                (search.selected as isize + delta).rem_euclid(count.max(1) as isize) as usize;
        }
        cx.notify();
    }

    pub fn activate_hit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Search(search)) = &self.modal else {
            return;
        };
        let hits = self.search_hits(&search.input.read(cx).value());
        let Some(hit) = hits.into_iter().nth(search.selected) else {
            return;
        };
        self.close_overlay(window, cx);
        self.do_act(hit.act, window, cx);
    }

    fn search_dialog(&self, search: &SearchState, cx: &mut Context<Self>) -> AnyElement {
        let hits = self.search_hits(&search.input.read(cx).value());
        let mut list = div()
            .id("search-hits")
            .max_h(px(380.))
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap(px(1.));
        if hits.is_empty() {
            list = list.child(div().p_3().text_color(rgb(FAINT)).child("Nothing found"));
        }
        for (index, hit) in hits.into_iter().enumerate() {
            let act = hit.act.clone();
            list = list.child(
                div()
                    .id(("hit", index))
                    .h(px(30.))
                    .px_2()
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(index == search.selected, |d| d.bg(rgb(SELECTED)))
                    .when(index != search.selected, |d| d.hover(|s| s.bg(rgb(HOVER))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_overlay(window, cx);
                        this.do_act(act.clone(), window, cx);
                    }))
                    .child(icon(hit.icon, 14., hit.color))
                    .child(hit.label)
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(rgb(FAINT)).child(hit.detail)),
            );
        }
        div()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "down" => this.move_search(1, cx),
                    "up" => this.move_search(-1, cx),
                    _ => {}
                }
            }))
            .child(
                div()
                    .p_3()
                    .border_b_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child(Input::new(&search.input)),
            )
            .child(list)
            .into_any_element()
    }

    // ---- settings, keymap, confirm, notifications -----------------------------------

    fn settings_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let row = |label: &'static str, options: Vec<Stateful<Div>>| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(px(170.)).text_color(rgb(MUTED)).child(label))
                .child(div().flex().gap_2().children(options))
        };
        let settings = &self.settings;
        let row_limits = [100usize, 500, 1000, 5000].map(|value| {
            choice(
                ("rl", value),
                value.to_string(),
                settings.row_limit == value,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.row_limit = value;
                this.save_settings(cx);
            }))
        });
        let timeouts = [5u64, 10, 30, 60].map(|value| {
            choice(
                ("to", value as usize),
                format!("{value} s"),
                settings.timeout_secs == value,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.timeout_secs = value;
                this.save_settings(cx);
            }))
        });
        let fonts = [12usize, 13, 14, 15, 16].map(|value| {
            choice(
                ("fs", value),
                format!("{value} px"),
                settings.font_size as usize == value,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.font_size = value as f32;
                this.save_settings(cx);
            }))
        });
        let toggle = |prefix: &'static str, current: bool, act: Act, cx: &mut Context<Self>| {
            vec![
                choice((prefix, 1usize), "On", current).on_click(Self::on_act_if(
                    cx,
                    act.clone(),
                    !current,
                )),
                choice((prefix, 0usize), "Off", !current)
                    .on_click(Self::on_act_if(cx, act, current)),
            ]
        };
        let types = toggle("ct", settings.show_column_types, Act::ToggleColumnTypes, cx);
        let system = toggle(
            "st",
            settings.show_system_tables,
            Act::ToggleSystemTables,
            cx,
        );

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(40.))
                    .px_4()
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .border_b_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child("Settings"),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Query"))
                    .child(row("Rows per result", row_limits.into()))
                    .child(row("Query timeout", timeouts.into()))
                    .child(
                        div()
                            .mt_2()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Editor"),
                    )
                    .child(row("Font size", fonts.into()))
                    .child(
                        div()
                            .mt_2()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Database Explorer"),
                    )
                    .child(row("Show column types", types))
                    .child(row("Show system tables", system))
                    .child(div().mt_2().text_xs().text_color(rgb(FAINT)).child(format!(
                        "Saved automatically to {}/settings.json",
                        self.project.display()
                    ))),
            )
            .child(
                div()
                    .h(px(52.))
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_end()
                    .border_t_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child(dialog_button("settings-close", "Close", true).on_click(
                        cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                    )),
            )
            .into_any_element()
    }

    /// Like [`Workspace::on_act`], but does nothing unless `enabled` (used for On/Off pairs).
    pub fn on_act_if(
        cx: &mut Context<Self>,
        act: Act,
        enabled: bool,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| {
            if enabled {
                this.do_act(act.clone(), window, cx);
            }
        })
    }

    fn keymap_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = [
            ("Execute statement (or selection)", "⌘ ↵"),
            ("New query console", "⌘ T  /  ⇧ ⌘ L"),
            ("Close tab", "⌘ W"),
            ("Toggle Database Explorer", "⌘ 1"),
            ("Search Everywhere", "⇧ ⌘ A"),
            ("Data source properties", "⌘ ;"),
            ("Refresh selected data source", "⌘ R"),
            ("Settings", "⌘ ,"),
            ("Close dialog or menu", "Esc"),
            ("Quit", "⌘ Q"),
        ];
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(40.))
                    .px_4()
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .border_b_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child("Keyboard Shortcuts"),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(rows.map(|(label, keys)| {
                        div()
                            .flex()
                            .justify_between()
                            .child(div().text_color(rgb(TEXT)).child(label))
                            .child(div().text_color(rgb(DB_ICON)).child(keys))
                    })),
            )
            .child(
                div()
                    .h(px(52.))
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_end()
                    .border_t_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child(dialog_button("keys-close", "Close", true).on_click(
                        cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                    )),
            )
            .into_any_element()
    }

    fn confirm_dialog(
        &self,
        message: &str,
        label: &'static str,
        act: &Act,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let act = act.clone();
        div()
            .flex()
            .flex_col()
            .child(div().p_4().text_color(rgb(TEXT)).child(message.to_owned()))
            .child(
                div()
                    .h(px(52.))
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(dialog_button("confirm-cancel", "Cancel", false).on_click(
                        cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                    ))
                    .child(
                        dialog_button("confirm-ok", label, true).on_click(Self::on_act(cx, act)),
                    ),
            )
            .into_any_element()
    }

    fn notifications_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div()
            .id("notes")
            .max_h(px(360.))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        if self.notes.is_empty() {
            list = list.child(div().p_4().text_color(rgb(FAINT)).child("No notifications"));
        }
        for (index, note) in self.notes.iter().enumerate().rev() {
            list = list.child(
                div()
                    .id(("note", index))
                    .px_3()
                    .py_2()
                    .flex()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child(if note.error {
                        icon(IconName::CircleAlert, 14., ERROR)
                    } else {
                        icon(IconName::CircleCheck, 14., RUN)
                    })
                    .child(div().flex_1().min_w_0().child(note.text.clone())),
            );
        }
        // Anchored above the status bar, like an IDE notification popup.
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
            )
            .child(
                div()
                    .absolute()
                    .right(px(12.))
                    .bottom(px(36.))
                    .w(px(400.))
                    .bg(rgb(POPUP_BG))
                    .border_1()
                    .border_color(rgb(POPUP_BORDER))
                    .rounded(px(10.))
                    .shadow_lg()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(px(36.))
                            .px_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(rgb(POPUP_BORDER))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Notifications"),
                            )
                            .child(
                                div()
                                    .id("notes-clear")
                                    .text_xs()
                                    .text_color(rgb(DB_ICON))
                                    .hover(|s| s.underline())
                                    .child("Clear All")
                                    .on_click(Self::on_act(cx, Act::ClearNotes)),
                            ),
                    )
                    .child(list),
            )
            .into_any_element()
    }

    // ---- layers ---------------------------------------------------------------------------

    fn modal_frame(
        &self,
        width: f32,
        top: bool,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(rgba(DIM))
            .flex()
            .justify_center()
            .when(top, |d| d.items_start().pt(px(90.)))
            .when(!top, |d| d.items_center())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
            )
            .child(
                div()
                    .w(px(width))
                    .bg(rgb(POPUP_BG))
                    .border_1()
                    .border_color(rgb(POPUP_BORDER))
                    .rounded(px(10.))
                    .shadow_lg()
                    .overflow_hidden()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(content),
            )
            .into_any_element()
    }

    fn menu_height(items: &[MenuItem]) -> f32 {
        items
            .iter()
            .map(|i| if i.separator { 9. } else { 26. })
            .sum::<f32>()
            + 8.
    }

    /// One popup panel. Root rows track hover so a row with children opens its submenu.
    fn menu_panel(
        &self,
        items: &[MenuItem],
        x: f32,
        y: f32,
        width: f32,
        root: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut panel = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .py(px(4.))
            .bg(rgb(POPUP_BG))
            .border_1()
            .border_color(rgb(POPUP_BORDER))
            .rounded(px(8.))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        let open_sub = self.menu.as_ref().and_then(|m| m.open_sub);
        for (index, item) in items.iter().enumerate() {
            if item.separator {
                panel = panel.child(div().h(px(1.)).mx_2().my(px(4.)).bg(rgb(POPUP_BORDER)));
                continue;
            }
            let has_children = !item.children.is_empty();
            let tail = if has_children {
                div().child(icon(IconName::ChevronRight, 13., MUTED))
            } else {
                div().text_color(rgb(FAINT)).child(item.shortcut)
            };
            let mut row = div()
                .id((if root { "menu-item" } else { "submenu-item" }, index))
                .h(px(26.))
                .mx(px(4.))
                .px_2()
                .rounded(px(5.))
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(14.)).flex_shrink_0().children(
                    (item.checked == Some(true)).then(|| icon(IconName::Check, 13., TEXT)),
                ))
                .child(
                    div()
                        .w(px(16.))
                        .flex_shrink_0()
                        .children(item.icon.map(|glyph| icon(glyph, 14., MUTED))),
                )
                .child(div().flex_1().whitespace_nowrap().child(item.label.clone()))
                .child(tail)
                .when(root && open_sub == Some(index), |d| d.bg(rgb(SELECTED)));
            if root {
                row = row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if !*hovered {
                        return;
                    }
                    if let Some(menu) = &mut this.menu {
                        let wanted = has_children.then_some(index);
                        if menu.open_sub != wanted {
                            menu.open_sub = wanted;
                            cx.notify();
                        }
                    }
                }));
            }
            row = match (&item.act, has_children) {
                (Some(act), _) => row
                    .hover(|s| s.bg(rgb(SELECTED)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(Self::on_act(cx, act.clone())),
                (None, true) => row
                    .hover(|s| s.bg(rgb(SELECTED)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                (None, false) => row.text_color(rgb(FAINT)),
            };
            panel = panel.child(row);
        }
        panel
    }

    fn menu_layer(&self, menu: &Menu, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let width = 280.;
        let viewport = window.viewport_size();
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let height = Self::menu_height(&menu.items);
        let x = f32::from(menu.pos.x).min(vw - width - 8.).max(8.);
        let y = f32::from(menu.pos.y).min(vh - height - 8.).max(8.);
        let mut layer = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
            )
            .child(self.menu_panel(&menu.items, x, y, width, true, cx));
        if let Some(index) = menu.open_sub {
            if let Some(parent) = menu.items.get(index).filter(|i| !i.children.is_empty()) {
                let offset: f32 = menu.items[..index]
                    .iter()
                    .map(|i| if i.separator { 9. } else { 26. })
                    .sum();
                let sub_width = 260.;
                let sub_x = if x + width + sub_width + 8. > vw {
                    x - sub_width + 4.
                } else {
                    x + width - 4.
                };
                let sub_height = Self::menu_height(&parent.children);
                let sub_y = (y + 4. + offset - 4.).min(vh - sub_height - 8.).max(8.);
                layer = layer.child(self.menu_panel(
                    &parent.children,
                    sub_x,
                    sub_y,
                    sub_width,
                    false,
                    cx,
                ));
            }
        }
        layer.into_any_element()
    }

    pub fn overlay(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let modal = self.modal.as_ref().map(|modal| match modal {
            Modal::DataSource(form) => {
                let content = self.ds_dialog(form, cx);
                self.modal_frame(760., false, content, cx)
            }
            Modal::Search(search) => {
                let content = self.search_dialog(search, cx);
                self.modal_frame(620., true, content, cx)
            }
            Modal::Settings => {
                let content = self.settings_dialog(cx);
                self.modal_frame(560., false, content, cx)
            }
            Modal::Keymap => {
                let content = self.keymap_dialog(cx);
                self.modal_frame(460., false, content, cx)
            }
            Modal::Confirm {
                message,
                confirm_label,
                act,
            } => {
                let content = self.confirm_dialog(message, confirm_label, act, cx);
                self.modal_frame(440., false, content, cx)
            }
            Modal::Rename { old, input, .. } => {
                let content = self.rename_dialog(old, input, cx);
                self.modal_frame(440., false, content, cx)
            }
            Modal::Notifications => self.notifications_panel(cx),
        });
        let menu = self
            .menu
            .as_ref()
            .map(|menu| self.menu_layer(menu, window, cx));
        let toast = self
            .toast
            .as_ref()
            .filter(|_| !matches!(self.modal, Some(Modal::Notifications)))
            .map(|(_, text, error)| {
                div()
                    .id("toast")
                    .absolute()
                    .right(px(16.))
                    .bottom(px(40.))
                    .w(px(360.))
                    .px_3()
                    .py_2()
                    .flex()
                    .gap_2()
                    .bg(rgb(POPUP_BG))
                    .border_1()
                    .border_color(rgb(if *error { 0x6e3a40 } else { POPUP_BORDER }))
                    .rounded(px(8.))
                    .shadow_lg()
                    .child(if *error {
                        icon(IconName::CircleAlert, 14., ERROR)
                    } else {
                        icon(IconName::CircleCheck, 14., RUN)
                    })
                    .child(div().flex_1().min_w_0().child(text.clone()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toast = None;
                        cx.notify();
                    }))
            });
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .children(modal)
            .children(toast)
            .children(menu)
            .into_any_element()
    }
}
