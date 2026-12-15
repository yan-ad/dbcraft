//! Menus, modal dialogs and toasts layered over the workspace.

use crate::{
    theme::*,
    ui::*,
    workspace::{Act, DsForm, Menu, MenuItem, Modal, SchemaPicker, SearchState, Workspace},
};
use dbcraft::db::{self, DataSource, Kind, ObjectKind, Ssl};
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

    fn text_input(
        window: &mut Window,
        cx: &mut Context<Self>,
        placeholder: &str,
        value: impl Into<SharedString>,
        masked: bool,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder.to_owned())
                .default_value(value)
        });
        if masked {
            input.update(cx, |state, cx| state.set_masked(true, window, cx));
        }
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.apply_ds_form(true, window, cx),
                InputEvent::Change => {
                    if let Some(Modal::DataSource(form)) = &mut this.modal {
                        form.test = None;
                    }
                }
                _ => {}
            },
        )
        .detach();
        input
    }

    fn unique_name(&self, kind: Kind) -> String {
        let taken = self
            .sources
            .iter()
            .filter(|s| s.cfg.name.starts_with(kind.label()))
            .count();
        if taken == 0 {
            kind.label().into()
        } else {
            format!("{} {}", kind.label(), taken + 1)
        }
    }

    pub fn open_ds_form(
        &mut self,
        editing: Option<u64>,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = editing
            .and_then(|id| self.source(id))
            .map(|s| s.cfg.clone());
        let cfg = existing.clone().unwrap_or_else(|| {
            let mut cfg = DataSource::blank(0, self.unique_name(kind), kind);
            cfg.path = Some(String::new());
            cfg
        });
        let builtin = existing
            .as_ref()
            .is_some_and(|c| c.kind == Kind::Sqlite && c.path.is_none());
        let form = DsForm {
            editing,
            kind: cfg.kind,
            name: Self::text_input(window, cx, "Name", cfg.name.clone(), false),
            host: Self::text_input(window, cx, "localhost", cfg.host.clone(), false),
            port: Self::text_input(
                window,
                cx,
                "Port",
                if cfg.port == 0 {
                    String::new()
                } else {
                    cfg.port.to_string()
                },
                false,
            ),
            user: Self::text_input(window, cx, "User", cfg.user.clone(), false),
            password: Self::text_input(window, cx, "Password", cfg.password.clone(), true),
            database: Self::text_input(
                window,
                cx,
                cfg.kind.database_hint(),
                cfg.database.clone(),
                false,
            ),
            url: Self::text_input(
                window,
                cx,
                "Optional, e.g. a full connection URL",
                cfg.url.clone(),
                false,
            ),
            path: Self::text_input(
                window,
                cx,
                if builtin {
                    "Built-in demo database"
                } else {
                    "/path/to/database.db  (or :memory:)"
                },
                cfg.path.clone().unwrap_or_default(),
                false,
            ),
            ssl: cfg.ssl,
            read_only: cfg.read_only,
            schemas: cfg.schemas.clone(),
            testing: false,
            test: None,
        };
        form.name.read(cx).focus_handle(cx).focus(window, cx);
        self.modal = Some(Modal::DataSource(form));
        cx.notify();
    }

    /// Switches the engine of the form being edited, adopting that engine's defaults for
    /// fields the user has not changed.
    fn set_form_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::DataSource(form)) = &mut self.modal else {
            return;
        };
        if form.kind == kind || form.editing.is_some() {
            return;
        }
        let old = form.kind;
        let untouched = |input: &Entity<InputState>, cx: &App, default: String| {
            let value = input.read(cx).value();
            value.is_empty() || *value == default
        };
        if untouched(&form.port, cx, old.default_port().to_string()) {
            let port = if kind.default_port() == 0 {
                String::new()
            } else {
                kind.default_port().to_string()
            };
            form.port.update(cx, |i, cx| i.set_value(port, window, cx));
        }
        if untouched(&form.user, cx, old.default_user().to_owned()) {
            form.user.update(cx, |i, cx| {
                i.set_value(kind.default_user().to_owned(), window, cx)
            });
        }
        if untouched(&form.host, cx, "localhost".into()) && kind.is_remote() {
            form.host
                .update(cx, |i, cx| i.set_value("localhost", window, cx));
        }
        let current = form.name.read(cx).value().to_string();
        let generic = current.starts_with(old.label());
        form.kind = kind;
        form.test = None;
        let taken = self
            .sources
            .iter()
            .filter(|s| s.cfg.name.starts_with(kind.label()))
            .count();
        if generic {
            let name = if taken == 0 {
                kind.label().to_owned()
            } else {
                format!("{} {}", kind.label(), taken + 1)
            };
            if let Some(Modal::DataSource(form)) = &self.modal {
                form.name.update(cx, |i, cx| i.set_value(name, window, cx));
            }
        }
        cx.notify();
    }

    /// Builds a data source from the dialog fields.
    fn form_config(&self, cx: &App) -> Option<DataSource> {
        let Some(Modal::DataSource(form)) = &self.modal else {
            return None;
        };
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let mut cfg = DataSource::blank(form.editing.unwrap_or(0), value(&form.name), form.kind);
        if form.kind == Kind::Sqlite {
            let path = value(&form.path);
            cfg.path = if path.is_empty() { None } else { Some(path) };
        } else {
            cfg.host = value(&form.host);
            cfg.port = value(&form.port).parse().unwrap_or(0);
            cfg.user = value(&form.user);
            // Passwords keep their exact spacing.
            cfg.password = form.password.read(cx).value().to_string();
            cfg.database = value(&form.database);
            cfg.url = value(&form.url);
            cfg.ssl = form.ssl;
            cfg.schemas = form.schemas.clone();
        }
        cfg.read_only = form.read_only;
        Some(cfg)
    }

    fn validate_config(&self, cfg: &DataSource, cx: &App) -> Result<(), String> {
        if cfg.name.is_empty() {
            return Err("Name is required.".into());
        }
        let Some(Modal::DataSource(form)) = &self.modal else {
            return Ok(());
        };
        let builtin = form
            .editing
            .and_then(|id| self.source(id))
            .is_some_and(|s| s.cfg.kind == Kind::Sqlite && s.cfg.path.is_none());
        match cfg.kind {
            Kind::Sqlite if cfg.path.is_none() && !builtin => {
                Err("Specify a file or :memory:.".into())
            }
            Kind::Sqlite => Ok(()),
            _ => {
                if cfg.url.is_empty() && cfg.host.is_empty() {
                    return Err("Host is required.".into());
                }
                let port = form.port.read(cx).value().trim().to_owned();
                if cfg.url.is_empty() && !port.is_empty() && port.parse::<u16>().is_err() {
                    return Err("Port must be a number between 1 and 65535.".into());
                }
                Ok(())
            }
        }
    }

    fn set_form_message(&mut self, result: Option<Result<String, String>>, testing: bool) {
        if let Some(Modal::DataSource(form)) = &mut self.modal {
            form.test = result;
            form.testing = testing;
        }
    }

    pub fn apply_ds_form(&mut self, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut cfg) = self.form_config(cx) else {
            return;
        };
        if let Err(error) = self.validate_config(&cfg, cx) {
            self.set_form_message(Some(Err(error)), false);
            cx.notify();
            return;
        }
        let editing = cfg.id.ne(&0).then_some(cfg.id);
        let name = cfg.name.clone();
        let id = match editing {
            Some(id) => {
                let Some(source) = self.sources.iter_mut().find(|s| s.cfg.id == id) else {
                    return;
                };
                // The built-in demo keeps its (absent) path.
                if source.cfg.kind == Kind::Sqlite && source.cfg.path.is_none() {
                    cfg.path = None;
                }
                let changed = DataSource {
                    name: String::new(),
                    ..cfg.clone()
                } != DataSource {
                    name: String::new(),
                    ..source.cfg.clone()
                };
                source.cfg = cfg;
                self.save_sources(cx);
                if changed {
                    self.connect(id, cx);
                }
                id
            }
            None => {
                let id = self.next_source_id;
                self.next_source_id += 1;
                cfg.id = id;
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
        let Some(cfg) = self.form_config(cx) else {
            return;
        };
        if let Err(error) = self.validate_config(&cfg, cx) {
            self.set_form_message(Some(Err(error)), false);
            cx.notify();
            return;
        }
        // An unchanged password of a saved source is not retyped: nothing to do, it is in the form.
        self.set_form_message(None, true);
        let task = cx
            .background_executor()
            .spawn(async move { db::test(&cfg) });
        cx.spawn(async move |this, cx| {
            let result = task.await.map(|report| {
                let mut text = format!(
                    "Succeeded. {} · {:.0} ms",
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
        let list_row = |id: usize, name: String, kind: Kind, selected: bool| {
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
                .child(icon(kind_icon(kind), 14., kind_color(kind)))
                .child(name)
        };
        let mut list = div().flex().flex_col().gap(px(2.)).p_2();
        for source in &self.sources {
            let id = source.cfg.id;
            list = list.child(
                list_row(
                    id as usize,
                    source.cfg.name.clone(),
                    source.cfg.kind,
                    form.editing == Some(id),
                )
                .on_click(Self::on_act(cx, Act::EditDataSource(id))),
            );
        }
        if form.editing.is_none() {
            list = list.child(list_row(
                usize::MAX,
                form.name.read(cx).value().to_string(),
                form.kind,
                true,
            ));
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
                            .on_click(Self::menu_on_click(cx, |this| this.new_source_menu())),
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
                .flex_1()
                .min_w_0()
                .gap_2()
                .items_start()
                .text_color(rgb(ERROR))
                .child(
                    div()
                        .pt(px(2.))
                        .child(icon(IconName::CircleAlert, 14., ERROR)),
                )
                .child(div().flex_1().min_w_0().child(text.clone())),
            (None, false) => div(),
        };

        let row = |label: &'static str, content: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(field_label(label))
                .child(div().flex_1().min_w_0().child(content))
        };
        let hint_row = |text: &'static str| {
            div().flex().gap_2().child(div().w(px(72.))).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(FAINT))
                    .child(text),
            )
        };

        let mut types = div().flex().flex_wrap().gap_1();
        for kind in Kind::ALL {
            let selected = form.kind == kind;
            let locked = form.editing.is_some() && !selected;
            types = types.child(
                choice(("ds-kind", kind as usize), kind.label(), selected)
                    .when(locked, |c| c.opacity(0.4))
                    .when(form.editing.is_none(), |c| {
                        c.on_click(cx.listener(move |this, _, window, cx| {
                            this.set_form_kind(kind, window, cx)
                        }))
                    }),
            );
        }

        let mut right = div()
            .flex_1()
            .min_w_0()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(row("Name:", Input::new(&form.name).into_any_element()))
            .child(row("Type:", types.into_any_element()));

        if form.kind == Kind::Sqlite {
            right = right
                .child(row(
                    "File:",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&form.path)))
                        .child(tool_button("ds-browse", IconName::FolderOpen, "Choose a database file", false).on_click(cx.listener(|this, _, window, cx| this.browse_path(window, cx))))
                        .into_any_element(),
                ))
                .child(hint_row("Type a path, use ~/ for your home folder, or :memory: for a temporary database. A file that does not exist is created when you connect."));
        } else {
            right = right
                .child(row(
                    "Host:",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&form.host)))
                        .child(div().text_color(rgb(MUTED)).child("Port:"))
                        .child(div().w(px(90.)).child(Input::new(&form.port)))
                        .into_any_element(),
                ))
                .child(row("User:", Input::new(&form.user).into_any_element()))
                .child(row(
                    "Password:",
                    Input::new(&form.password).mask_toggle().into_any_element(),
                ))
                .child(row(
                    match form.kind {
                        Kind::Redis => "Database:",
                        Kind::Postgres => "Database:",
                        _ => "Database:",
                    },
                    Input::new(&form.database).into_any_element(),
                ));
            if matches!(form.kind, Kind::Mongo | Kind::Redis) {
                right = right.child(row("URL:", Input::new(&form.url).into_any_element()));
            }
            let mut ssl = div().flex().gap_1();
            for (value, label) in [
                (Ssl::Disable, "Disable"),
                (Ssl::Prefer, "Prefer"),
                (Ssl::Require, "Require"),
            ] {
                ssl = ssl.child(
                    choice(("ds-ssl", value as usize), label, form.ssl == value).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(Modal::DataSource(form)) = &mut this.modal {
                                form.ssl = value;
                                form.test = None;
                            }
                            cx.notify();
                        }),
                    ),
                );
            }
            right = right.child(row("SSL:", ssl.into_any_element()));
            if let Some(id) = form.editing {
                right = right.child(row(
                    "Schemas:",
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            dialog_button("ds-schemas", "Choose Schemas…", false)
                                .on_click(Self::on_act(cx, Act::PickSchemas(id))),
                        )
                        .child(div().text_xs().text_color(rgb(FAINT)).child(
                            if form.schemas.is_empty() {
                                "Default only".to_owned()
                            } else {
                                format!("{} selected", form.schemas.len())
                            },
                        ))
                        .into_any_element(),
                ));
            }
            right = right.child(hint_row(match form.kind {
                Kind::Postgres => "Supports PostgreSQL 9.4 and newer (SCRAM-SHA-256, md5 and trust). Leave Database empty to use the user name.",
                Kind::MySql | Kind::MariaDb => "Supports MySQL 5.5 – 9.x and MariaDB 10.x – 11.x. Leave Database empty to browse every database.",
                Kind::Mongo => "Supports MongoDB 4.0 and newer. Authenticates against the admin database. A URL (mongodb:// or mongodb+srv://) overrides host and port.",
                Kind::Redis => "Supports Redis 5 – 8 and Valkey. Database is the numeric index (0–15). A URL (redis:// or rediss://) overrides host and port.",
                Kind::Sqlite => "",
            }));
        }
        if form.kind == Kind::Sqlite {
            right = right.child(
                div().flex().gap_2().child(div().w(px(72.))).child(
                    Checkbox::new("ds-ro")
                        .label("Open file read-only")
                        .checked(form.read_only)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            if let Some(Modal::DataSource(form)) = &mut this.modal {
                                form.read_only = *checked;
                                form.test = None;
                            }
                            cx.notify();
                        })),
                ),
            );
        }
        right = right.child(
            div()
                .mt_2()
                .flex()
                .items_start()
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
            .h(px(500.))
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

    // ---- schema chooser -------------------------------------------------------------

    pub fn open_schema_picker(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(source) = self.source(id) else {
            return;
        };
        let cfg = source.cfg.clone();
        // Without an explicit choice the source shows its default schema(s).
        let mut selected: std::collections::HashSet<String> = cfg.schemas.iter().cloned().collect();
        if selected.is_empty() {
            selected.extend(source.schema.iter().map(|t| t.schema.clone()));
            if !cfg.database.is_empty() && cfg.kind != Kind::Redis {
                selected.insert(cfg.database.clone());
            }
        }
        let conn = source.conn.clone();
        self.modal = Some(Modal::Schemas(SchemaPicker {
            source: id,
            all: None,
            error: None,
            selected,
        }));
        cx.notify();
        let Some(conn) = conn else {
            if let Some(Modal::Schemas(picker)) = &mut self.modal {
                picker.error = Some("Connect the data source first.".into());
            }
            return;
        };
        let task = cx.background_executor().spawn(async move {
            let mut guard = conn.lock().unwrap_or_else(|e| e.into_inner());
            db::list_schemas(&mut guard)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Modal::Schemas(picker)) = &mut this.modal
                    && picker.source == id
                {
                    match result {
                        Ok(list) => picker.all = Some(list),
                        Err(error) => picker.error = Some(error),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn apply_schema_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Schemas(picker)) = &self.modal else {
            return;
        };
        let (id, all) = (picker.source, picker.all.clone().unwrap_or_default());
        let chosen: Vec<String> = all
            .iter()
            .filter(|s| picker.selected.contains(*s))
            .cloned()
            .collect();
        self.close_overlay(window, cx);
        if let Some(source) = self.sources.iter_mut().find(|s| s.cfg.id == id) {
            source.cfg.schemas = chosen;
        }
        self.save_sources(cx);
        self.refresh_source(id, cx);
        if let Some(source) = self.source(id) {
            let _ = source;
            self.expanded.insert(format!("ds:{id}"));
        }
    }

    fn schema_dialog(&self, picker: &SchemaPicker, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.source_kind(picker.source);
        let mut list = div()
            .id("schema-list")
            .flex()
            .flex_col()
            .max_h(px(360.))
            .overflow_y_scroll()
            .px_2()
            .py_1();
        match (&picker.all, &picker.error) {
            (_, Some(error)) => {
                list = list.child(div().p_3().text_color(rgb(ERROR)).child(error.clone()));
            }
            (None, None) => {
                list = list.child(div().p_3().text_color(rgb(MUTED)).child("Loading…"));
            }
            (Some(all), None) => {
                let everything = !all.is_empty() && all.iter().all(|s| picker.selected.contains(s));
                list = list.child(
                    div().h(px(28.)).px_2().flex().items_center().gap_2().child(
                        Checkbox::new("schema-all")
                            .label("All schemas")
                            .checked(everything)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                if let Some(Modal::Schemas(p)) = &mut this.modal {
                                    p.selected = if *checked {
                                        p.all.clone().unwrap_or_default().into_iter().collect()
                                    } else {
                                        Default::default()
                                    };
                                }
                                cx.notify();
                            })),
                    ),
                );
                for (index, name) in all.iter().enumerate() {
                    let checked = picker.selected.contains(name);
                    let toggle = name.clone();
                    list = list.child(
                        div().h(px(26.)).px_2().flex().items_center().gap_2().child(
                            Checkbox::new(("schema", index))
                                .label(name.clone())
                                .checked(checked)
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    if let Some(Modal::Schemas(p)) = &mut this.modal {
                                        if *on {
                                            p.selected.insert(toggle.clone());
                                        } else {
                                            p.selected.remove(&toggle);
                                        }
                                    }
                                    cx.notify();
                                })),
                        ),
                    );
                }
            }
        }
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
                    .child(format!(
                        "Choose {}s to show",
                        match kind {
                            Kind::Postgres => "schema",
                            Kind::Sqlite => "schema",
                            _ => "database",
                        }
                    )),
            )
            .child(list)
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
                    .child(dialog_button("schema-cancel", "Cancel", false).on_click(
                        cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                    ))
                    .child(dialog_button("schema-ok", "OK", true).on_click(
                        cx.listener(|this, _, window, cx| this.apply_schema_picker(window, cx)),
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
        let sql = self.source_kind(source).rename_text(&old, &new);
        let new_id = match old.split_once('.') {
            Some((schema, _)) => format!("{schema}.{new}"),
            None => new.clone(),
        };
        for tab in self
            .tabs
            .iter_mut()
            .filter(|t| t.source == source && t.title == old)
        {
            tab.title = new_id.clone();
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
                        label: table.label.clone(),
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
        if let Some(index) = menu.open_sub
            && let Some(parent) = menu.items.get(index).filter(|i| !i.children.is_empty())
        {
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
            layer =
                layer.child(self.menu_panel(&parent.children, sub_x, sub_y, sub_width, false, cx));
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
            Modal::Schemas(picker) => {
                let content = self.schema_dialog(picker, cx);
                self.modal_frame(420., false, content, cx)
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
