//! Menus, modal dialogs and toasts layered over the workspace.

use crate::{
    theme::*,
    ui::*,
    workspace::{Act, DsForm, DsTab, Menu, MenuItem, Modal, SchemaPicker, SearchState, Workspace},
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
                    cx.notify();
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
        let plain = |window: &mut Window, cx: &mut Context<Self>, hint: &str, value: &str| {
            Self::text_input(window, cx, hint, value.to_owned(), false)
        };
        let port = if cfg.port == 0 {
            String::new()
        } else {
            cfg.port.to_string()
        };
        let props = cfg
            .kind
            .properties()
            .iter()
            .map(|(name, hint, _)| {
                let value = cfg.props.get(*name).map(String::as_str).unwrap_or("");
                (*name, plain(window, cx, hint, value))
            })
            .collect();
        let form = DsForm {
            editing,
            kind: cfg.kind,
            tab: DsTab::General,
            name: plain(window, cx, "Name", &cfg.name),
            host: plain(window, cx, "localhost", &cfg.host),
            port: plain(window, cx, "Port", &port),
            user: plain(window, cx, "User", &cfg.user),
            password: Self::text_input(window, cx, "Password", cfg.password.clone(), true),
            database: plain(window, cx, cfg.kind.database_hint(), &cfg.database),
            url: plain(window, cx, "e.g. a full connection URL", &cfg.url),
            path: plain(
                window,
                cx,
                if builtin {
                    "Built-in demo database"
                } else {
                    "/path/to/database.db  (or :memory:)"
                },
                cfg.path.as_deref().unwrap_or(""),
            ),
            socket: plain(window, cx, "/var/run/mysqld/mysqld.sock", &cfg.socket),
            ssh_host: plain(window, cx, "bastion.example.com", &cfg.ssh.host),
            ssh_port: plain(window, cx, "22", &cfg.ssh.port.to_string()),
            ssh_user: plain(window, cx, "SSH user", &cfg.ssh.user),
            ssh_key: plain(window, cx, "~/.ssh/id_ed25519", &cfg.ssh.key_file),
            ssh_secret: Self::text_input(window, cx, "", cfg.ssh.secret.clone(), true),
            ca_file: plain(
                window,
                cx,
                "PEM file; empty uses the system trust store",
                &cfg.ca_file,
            ),
            client_cert: plain(window, cx, "PEM file", &cfg.client_cert),
            client_key: plain(window, cx, "PEM file, unencrypted PKCS#8", &cfg.client_key),
            time_zone: plain(
                window,
                cx,
                "e.g. UTC or Asia/Jakarta; empty keeps the server's",
                &cfg.time_zone,
            ),
            startup: plain(
                window,
                cx,
                "Statements run after connecting, separated by ;",
                &cfg.startup_script,
            ),
            object_filter: plain(
                window,
                cx,
                "e.g. user*, order_*  (empty shows everything)",
                &cfg.object_filter,
            ),
            schema_search: plain(window, cx, "Search", ""),
            props,
            conn_type: cfg.conn_type,
            auth: cfg.auth,
            save_password: cfg.save_password,
            ssl: cfg.ssl,
            ssh_enabled: cfg.ssh.enabled,
            ssh_auth: cfg.ssh.auth,
            read_only: cfg.read_only,
            manual_tx: cfg.manual_tx,
            all_schemas: cfg.all_schemas,
            schemas: cfg.schemas.clone(),
            schema_list: None,
            schema_error: None,
            schema_loading: false,
            testing: false,
            test: None,
        };
        form.name.read(cx).focus_handle(cx).focus(window, cx);
        self.modal = Some(Modal::DataSource(form));
        cx.notify();
    }

    /// Builds a data source from the dialog fields.
    fn form_config(&self, cx: &App) -> Option<DataSource> {
        let Some(Modal::DataSource(form)) = &self.modal else {
            return None;
        };
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let mut cfg = DataSource::blank(form.editing.unwrap_or(0), value(&form.name), form.kind);
        cfg.read_only = form.read_only;
        cfg.manual_tx = form.manual_tx;
        cfg.startup_script = value(&form.startup);
        if form.kind == Kind::Sqlite {
            let path = value(&form.path);
            cfg.path = if path.is_empty() { None } else { Some(path) };
            return Some(cfg);
        }
        cfg.host = value(&form.host);
        cfg.port = value(&form.port).parse().unwrap_or(0);
        cfg.user = value(&form.user);
        // Passwords keep their exact spacing.
        cfg.password = form.password.read(cx).value().to_string();
        cfg.database = value(&form.database);
        cfg.url = value(&form.url);
        cfg.conn_type = form.conn_type;
        cfg.socket = value(&form.socket);
        cfg.auth = form.auth;
        cfg.save_password = form.save_password;
        cfg.ssl = form.ssl;
        cfg.ca_file = value(&form.ca_file);
        cfg.client_cert = value(&form.client_cert);
        cfg.client_key = value(&form.client_key);
        cfg.ssh = db::Ssh {
            enabled: form.ssh_enabled,
            host: value(&form.ssh_host),
            port: value(&form.ssh_port).parse().unwrap_or(22),
            user: value(&form.ssh_user),
            auth: form.ssh_auth,
            key_file: value(&form.ssh_key),
            secret: form.ssh_secret.read(cx).value().to_string(),
        };
        cfg.time_zone = value(&form.time_zone);
        cfg.object_filter = value(&form.object_filter);
        cfg.all_schemas = form.all_schemas;
        cfg.schemas = form.schemas.clone();
        for (name, input) in &form.props {
            let v = value(input);
            if !v.is_empty() {
                cfg.props.insert((*name).to_owned(), v);
            }
        }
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
        if cfg.kind == Kind::Sqlite {
            return if cfg.path.is_none() && !builtin {
                Err("Specify a file or :memory:.".into())
            } else {
                Ok(())
            };
        }
        match cfg.conn_type {
            db::ConnType::Url if cfg.url.is_empty() => {
                return Err("Enter a URL, or pick another connection type.".into());
            }
            db::ConnType::Socket if cfg.socket.is_empty() => {
                return Err("Socket path is required.".into());
            }
            db::ConnType::Default if cfg.host.is_empty() => return Err("Host is required.".into()),
            _ => {}
        }
        let port = form.port.read(cx).value().trim().to_owned();
        if cfg.conn_type == db::ConnType::Default
            && !port.is_empty()
            && port.parse::<u16>().is_err()
        {
            return Err("Port must be a number between 1 and 65535.".into());
        }
        if cfg.ssh.enabled && cfg.ssh.host.is_empty() {
            return Err("SSH tunnel: enter the SSH host (SSH/SSL tab).".into());
        }
        for (name, input) in &form.props {
            let v = input.read(cx).value().trim().to_owned();
            if *name == "connect_timeout" && !v.is_empty() && v.parse::<u64>().is_err() {
                return Err("connect_timeout must be a number of seconds (Advanced tab).".into());
            }
        }
        Ok(())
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

    /// Lets the user pick a file into one of the dialog's path fields.
    fn browse_into(
        &mut self,
        target: Entity<InputState>,
        directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let value = path.to_string_lossy().into_owned();
                target.update(cx, |input, cx| input.set_value(value, window, cx));
                this.set_form_message(None, false);
                cx.notify();
            });
        })
        .detach();
    }

    /// Fills the Schemas tab with what the server offers.
    fn load_form_schemas(&mut self, cx: &mut Context<Self>) {
        let Some(cfg) = self.form_config(cx) else {
            return;
        };
        if let Err(error) = self.validate_config(&cfg, cx) {
            if let Some(Modal::DataSource(form)) = &mut self.modal {
                form.schema_error = Some(error);
            }
            cx.notify();
            return;
        }
        if let Some(Modal::DataSource(form)) = &mut self.modal {
            form.schema_loading = true;
            form.schema_error = None;
        }
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { db::list_for(&cfg) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Modal::DataSource(form)) = &mut this.modal {
                    form.schema_loading = false;
                    match result {
                        Ok(list) => form.schema_list = Some(list),
                        Err(error) => form.schema_error = Some(error),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn set_tab(&mut self, tab: DsTab, cx: &mut Context<Self>) {
        let mut load = false;
        if let Some(Modal::DataSource(form)) = &mut self.modal {
            form.tab = tab;
            load = tab == DsTab::Schemas
                && form.schema_list.is_none()
                && !form.schema_loading
                && form.schema_error.is_none();
        }
        if load {
            self.load_form_schemas(cx);
        }
        cx.notify();
    }

    /// A pill that edits the form: `set` runs on the form when clicked.
    fn chip(
        cx: &mut Context<Self>,
        id: (&'static str, usize),
        label: &'static str,
        selected: bool,
        set: impl Fn(&mut DsForm) + 'static,
    ) -> Stateful<Div> {
        choice(id, label, selected).on_click(cx.listener(move |this, _, _, cx| {
            if let Some(Modal::DataSource(form)) = &mut this.modal {
                set(form);
                form.test = None;
            }
            cx.notify();
        }))
    }

    fn check(
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        checked: bool,
        set: impl Fn(&mut DsForm, bool) + 'static,
    ) -> Checkbox {
        Checkbox::new(id)
            .label(label)
            .checked(checked)
            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                if let Some(Modal::DataSource(form)) = &mut this.modal {
                    set(form, *on);
                    form.test = None;
                }
                cx.notify();
            }))
    }

    fn file_row(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        input: &Entity<InputState>,
    ) -> Div {
        let target = input.clone();
        lrow(
            label,
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(input)))
                .child(
                    tool_button(id, IconName::FolderOpen, "Choose a file", false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.browse_into(target.clone(), false, window, cx)
                        }),
                    ),
                )
                .into_any_element(),
        )
    }

    fn tab_general(&self, form: &DsForm, cx: &mut Context<Self>) -> Div {
        use db::{Auth, ConnType, SavePassword};
        let mut page = div().flex().flex_col().gap_3();
        if form.kind == Kind::Sqlite {
            let target = form.path.clone();
            return page
                .child(lrow(
                    "File:",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&form.path)))
                        .child(
                            tool_button("ds-browse", IconName::FolderOpen, "Choose a database file", false)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.browse_into(target.clone(), false, window, cx)
                                })),
                        )
                        .into_any_element(),
                ))
                .child(hint("Type a path, use ~/ for your home folder, or :memory: for a temporary database. A file that does not exist is created when you connect."));
        }
        page = page.child(lrow(
            "Driver:",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(kind_glyph(form.kind, 15., kind_color(form.kind), false))
                .child(format!("{} (native)", form.kind.label()))
                .into_any_element(),
        ));
        page = page.child(hint(form.kind.driver_note()));
        let socket_ok = matches!(form.kind, Kind::Postgres | Kind::MySql | Kind::MariaDb);
        let mut types = div().flex().gap_1().child(Self::chip(
            cx,
            ("ds-ct", 0),
            "default",
            form.conn_type == ConnType::Default,
            |f| f.conn_type = ConnType::Default,
        ));
        if socket_ok {
            types = types.child(Self::chip(
                cx,
                ("ds-ct", 1),
                "Unix Socket",
                form.conn_type == ConnType::Socket,
                |f| f.conn_type = ConnType::Socket,
            ));
        }
        types = types.child(Self::chip(
            cx,
            ("ds-ct", 2),
            "URL only",
            form.conn_type == ConnType::Url,
            |f| f.conn_type = ConnType::Url,
        ));
        page = page.child(lrow("Connection type:", types.into_any_element()));
        match form.conn_type {
            ConnType::Default => {
                page = page.child(lrow(
                    "Host:",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&form.host)))
                        .child(div().text_color(rgb(MUTED)).child("Port:"))
                        .child(div().w(px(90.)).child(Input::new(&form.port)))
                        .into_any_element(),
                ));
            }
            ConnType::Socket => {
                page = page.child(self.file_row(cx, "ds-sock-browse", "Socket:", &form.socket));
            }
            ConnType::Url => {
                page = page.child(lrow("URL:", Input::new(&form.url).into_any_element()));
                page = page.child(hint("Used as typed. User, password and database below override what the URL carries."));
            }
        }
        page = page.child(lrow(
            "Authentication:",
            div()
                .flex()
                .gap_1()
                .child(Self::chip(
                    cx,
                    ("ds-auth", 0),
                    "User & Password",
                    form.auth == Auth::Password,
                    |f| f.auth = Auth::Password,
                ))
                .child(Self::chip(
                    cx,
                    ("ds-auth", 1),
                    "No auth",
                    form.auth == Auth::None,
                    |f| f.auth = Auth::None,
                ))
                .into_any_element(),
        ));
        if form.auth == Auth::Password {
            page = page
                .child(lrow("User:", Input::new(&form.user).into_any_element()))
                .child(lrow(
                    "Password:",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&form.password).mask_toggle()),
                        )
                        .child(div().text_color(rgb(MUTED)).child("Save:"))
                        .child(Self::chip(
                            cx,
                            ("ds-save", 0),
                            "Forever",
                            form.save_password == SavePassword::Forever,
                            |f| f.save_password = SavePassword::Forever,
                        ))
                        .child(Self::chip(
                            cx,
                            ("ds-save", 1),
                            "Until restart",
                            form.save_password == SavePassword::Session,
                            |f| f.save_password = SavePassword::Session,
                        ))
                        .child(Self::chip(
                            cx,
                            ("ds-save", 2),
                            "Never",
                            form.save_password == SavePassword::Never,
                            |f| f.save_password = SavePassword::Never,
                        ))
                        .into_any_element(),
                ));
            if form.save_password != SavePassword::Forever {
                page = page.child(hint("The password is not written to disk. After a restart, type it again here before connecting."));
            }
        }
        page = page.child(lrow(
            "Database:",
            Input::new(&form.database).into_any_element(),
        ));
        if form.conn_type != ConnType::Url {
            let preview = self
                .form_config(cx)
                .map(|c| c.preview_url())
                .unwrap_or_default();
            page = page
                .child(lrow(
                    "URL:",
                    div()
                        .px_2()
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(POPUP_BORDER))
                        .text_color(rgb(MUTED))
                        .child(preview)
                        .into_any_element(),
                ))
                .child(hint(
                    "Built from the fields above. Choose \"URL only\" to enter your own.",
                ));
        }
        page
    }

    fn tab_options(&self, form: &DsForm, cx: &mut Context<Self>) -> Div {
        let mut page = div().flex().flex_col().gap_3().child(section("Connection"));
        let ro_note = match form.kind {
            Kind::Postgres | Kind::MySql | Kind::MariaDb | Kind::Sqlite => "",
            _ => "Not enforced by this engine's native connector.",
        };
        page = page.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(Self::check(
                    cx,
                    "ds-ro",
                    "Read-only",
                    form.read_only,
                    |f, on| f.read_only = on,
                ))
                .child(div().text_xs().text_color(rgb(FAINT)).child(ro_note)),
        );
        if form.kind.is_sql() {
            page = page.child(lrow(
                "Transaction control:",
                div()
                    .flex()
                    .gap_1()
                    .child(Self::chip(cx, ("ds-tx", 0), "Auto", !form.manual_tx, |f| {
                        f.manual_tx = false
                    }))
                    .child(Self::chip(
                        cx,
                        ("ds-tx", 1),
                        "Manual",
                        form.manual_tx,
                        |f| f.manual_tx = true,
                    ))
                    .into_any_element(),
            ));
        }
        if matches!(form.kind, Kind::Postgres | Kind::MySql | Kind::MariaDb) {
            page = page.child(lrow(
                "Time zone:",
                Input::new(&form.time_zone).into_any_element(),
            ));
        }
        page.child(lrow(
            "Startup script:",
            Input::new(&form.startup).into_any_element(),
        ))
        .child(hint(match form.kind {
            Kind::Redis => "Redis commands, one per line, run right after connecting.",
            Kind::Mongo => "mongosh-style statements run right after connecting.",
            _ => "SQL run right after every connection, e.g. SET search_path TO app.",
        }))
    }

    fn tab_ssh_ssl(&self, form: &DsForm, cx: &mut Context<Self>) -> Div {
        use db::SshAuth;
        let ssh_on = form.ssh_enabled;
        let ssl_on = form.ssl != Ssl::Disable;
        let dim = |on: bool, content: Div| if on { content } else { content.opacity(0.45) };
        let mut page = div().flex().flex_col().gap_3().child(Self::check(
            cx,
            "ds-ssh",
            "Use SSH tunnel",
            ssh_on,
            |f, on| f.ssh_enabled = on,
        ));
        let mut ssh = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(lrow(
                "SSH host:",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&form.ssh_host)))
                    .child(div().text_color(rgb(MUTED)).child("Port:"))
                    .child(div().w(px(80.)).child(Input::new(&form.ssh_port)))
                    .into_any_element(),
            ))
            .child(lrow("User:", Input::new(&form.ssh_user).into_any_element()))
            .child(lrow(
                "Authentication:",
                div()
                    .flex()
                    .gap_1()
                    .child(Self::chip(
                        cx,
                        ("ds-sshauth", 0),
                        "Key pair",
                        form.ssh_auth == SshAuth::Key,
                        |f| f.ssh_auth = SshAuth::Key,
                    ))
                    .child(Self::chip(
                        cx,
                        ("ds-sshauth", 1),
                        "Password",
                        form.ssh_auth == SshAuth::Password,
                        |f| f.ssh_auth = SshAuth::Password,
                    ))
                    .child(Self::chip(
                        cx,
                        ("ds-sshauth", 2),
                        "SSH agent",
                        form.ssh_auth == SshAuth::Agent,
                        |f| f.ssh_auth = SshAuth::Agent,
                    ))
                    .into_any_element(),
            ));
        if form.ssh_auth == SshAuth::Key {
            ssh = ssh.child(self.file_row(cx, "ds-ssh-key", "Private key:", &form.ssh_key));
        }
        if form.ssh_auth != SshAuth::Agent {
            ssh = ssh.child(lrow(
                if form.ssh_auth == SshAuth::Key {
                    "Passphrase:"
                } else {
                    "Password:"
                },
                Input::new(&form.ssh_secret)
                    .mask_toggle()
                    .into_any_element(),
            ));
        }
        ssh = ssh
            .child(lrow(
                "Local port:",
                div().text_color(rgb(MUTED)).child("<Dynamic>").into_any_element(),
            ))
            .child(hint("Uses the system ssh client; the tunnel opens when the data source connects. The host above is resolved from the SSH server."));
        page = page.child(dim(ssh_on, ssh));
        page = page.child(div().h(px(1.)).bg(rgb(POPUP_BORDER)));
        page = page.child(Self::check(cx, "ds-ssl", "Use SSL", ssl_on, |f, on| {
            f.ssl = if on { Ssl::Prefer } else { Ssl::Disable }
        }));
        let mut modes = div().flex().gap_1();
        for (index, mode) in Ssl::MODES.into_iter().enumerate() {
            modes = modes.child(Self::chip(
                cx,
                ("ds-sslmode", index),
                mode.label(),
                form.ssl == mode,
                move |f| f.ssl = mode,
            ));
        }
        let ssl = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.file_row(cx, "ds-ca", "CA file:", &form.ca_file))
            .child(self.file_row(cx, "ds-cert", "Client certificate:", &form.client_cert))
            .child(self.file_row(cx, "ds-key", "Client key:", &form.client_key))
            .child(lrow("Mode:", modes.into_any_element()))
            .child(hint(match form.ssl {
                Ssl::Prefer => "Use TLS when the server offers it, without checking its certificate.",
                Ssl::Require => "TLS is required; the certificate is not checked.",
                Ssl::VerifyCa => "TLS is required and the certificate must chain to the CA file (or the system store).",
                Ssl::VerifyFull => "Like Verify CA, and the host name must match the certificate.",
                Ssl::Disable => "",
            }))
            .child(hint(match form.kind {
                Kind::MySql | Kind::MariaDb => "MySQL/MariaDB: client certificates are not supported yet; the CA file is.",
                Kind::Redis | Kind::Mongo => "Prefer is the same as no TLS here; pick Require or a Verify mode for TLS.",
                _ => "",
            }));
        page.child(dim(ssl_on, ssl))
    }

    fn tab_schemas(&self, form: &DsForm, cx: &mut Context<Self>) -> Div {
        let toolbar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                tool_button(
                    "ds-sch-refresh",
                    IconName::RefreshCw,
                    "Load schemas from the server",
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(Modal::DataSource(form)) = &mut this.modal {
                        form.schema_list = None;
                        form.schema_error = None;
                    }
                    this.load_form_schemas(cx);
                })),
            )
            .child(div().flex_1())
            .child(div().w(px(240.)).child(Input::new(&form.schema_search)));
        let query = form.schema_search.read(cx).value().to_lowercase();
        let mut list = div()
            .id("ds-schema-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .border_1()
            .border_color(rgb(POPUP_BORDER))
            .rounded(px(6.))
            .p_1();
        match (&form.schema_list, &form.schema_error) {
            (_, Some(error)) => {
                list = list.child(div().p_3().text_color(rgb(ERROR)).child(error.clone()));
            }
            (None, None) => {
                list = list.child(div().p_3().text_color(rgb(MUTED)).child(
                    if form.schema_loading {
                        "Loading…"
                    } else {
                        "Press refresh to load the list."
                    },
                ));
            }
            (Some(all), None) => {
                list = list.child(div().h(px(28.)).px_2().flex().items_center().child(
                    Self::check(
                        cx,
                        "ds-all-schemas",
                        "All schemas",
                        form.all_schemas,
                        |f, on| f.all_schemas = on,
                    ),
                ));
                for (index, name) in all.iter().enumerate() {
                    if !query.is_empty() && !name.to_lowercase().contains(&query) {
                        continue;
                    }
                    let checked = form.all_schemas || form.schemas.contains(name);
                    let toggle = name.clone();
                    list = list.child(
                        div().h(px(26.)).px_2().flex().items_center().child(
                            Checkbox::new(("ds-schema", index))
                                .label(name.clone())
                                .checked(checked)
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    if let Some(Modal::DataSource(f)) = &mut this.modal {
                                        if f.all_schemas {
                                            f.all_schemas = false;
                                            f.schemas = f.schema_list.clone().unwrap_or_default();
                                        }
                                        f.schemas.retain(|s| *s != toggle);
                                        if *on {
                                            f.schemas.push(toggle.clone());
                                        }
                                        f.test = None;
                                    }
                                    cx.notify();
                                })),
                        ),
                    );
                }
            }
        }
        let summary = if form.all_schemas {
            "Every non-system schema is shown.".to_owned()
        } else if form.schemas.is_empty() {
            "Nothing ticked: only the default schema is shown.".to_owned()
        } else {
            format!("{} selected.", form.schemas.len())
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .h_full()
            .child(toolbar)
            .child(list)
            .child(hint_wide(summary))
            .child(lrow(
                "Object filter:",
                Input::new(&form.object_filter).into_any_element(),
            ))
    }

    fn tab_advanced(&self, form: &DsForm) -> Div {
        let mut table = div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(rgb(POPUP_BORDER))
            .rounded(px(6.))
            .child(
                div()
                    .h(px(28.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_color(rgb(MUTED))
                    .border_b_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child(div().w(px(160.)).child("Name"))
                    .child(div().w(px(220.)).child("Value"))
                    .child("Description"),
            );
        for ((name, input), (_, _, description)) in form.props.iter().zip(form.kind.properties()) {
            table = table.child(
                div()
                    .min_h(px(34.))
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(160.)).child(*name))
                    .child(div().w(px(220.)).child(Input::new(input)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(FAINT))
                            .child(*description),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(table)
            .child(hint_wide(
            "Empty values use the driver default. These are applied when the data source connects."
                .into(),
        ))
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
                .child(kind_glyph(kind, 14., kind_color(kind), false))
                .child(name)
        };
        let mut list = div().flex().flex_col().gap(px(2.)).px_2().pb_2();
        list = list.child(
            div()
                .h(px(24.))
                .px_2()
                .text_xs()
                .flex()
                .items_center()
                .text_color(rgb(FAINT))
                .child("Project Data Sources"),
        );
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
            .w(px(210.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(POPUP_BORDER))
            .child(
                div()
                    .h(px(36.))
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

        let remote = form.kind != Kind::Sqlite;
        let mut tabs = div().flex().gap_1();
        let mut shown = vec![(DsTab::General, "General"), (DsTab::Options, "Options")];
        if remote {
            shown.extend([
                (DsTab::Ssh, "SSH/SSL"),
                (DsTab::Schemas, "Schemas"),
                (DsTab::Advanced, "Advanced"),
            ]);
        }
        for (index, (tab, label)) in shown.into_iter().enumerate() {
            tabs = tabs.child(
                choice(("ds-tab", index), label, form.tab == tab)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tab(tab, cx))),
            );
        }
        let body = match form.tab {
            DsTab::General => self.tab_general(form, cx),
            DsTab::Options => self.tab_options(form, cx),
            DsTab::Ssh if remote => self.tab_ssh_ssl(form, cx),
            DsTab::Schemas if remote => self.tab_schemas(form, cx),
            DsTab::Advanced if remote => self.tab_advanced(form),
            _ => self.tab_general(form, cx),
        };
        let right = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .p_4()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(lrow("Name:", Input::new(&form.name).into_any_element()))
                    .child(tabs),
            )
            .child(
                div()
                    .id("ds-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .py_2()
                    .child(body),
            )
            .child(
                div()
                    .min_h(px(46.))
                    .px_4()
                    .py_2()
                    .flex()
                    .items_start()
                    .gap_3()
                    .border_t_1()
                    .border_color(rgb(POPUP_BORDER))
                    .child(
                        dialog_button("ds-test", "Test Connection", false)
                            .on_click(cx.listener(|this, _, _, cx| this.test_ds_form(cx))),
                    )
                    .child(div().flex_1().min_w_0().pt(px(4.)).child(status)),
            );

        div()
            .flex()
            .flex_col()
            .h(px(620.))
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
            let mut row =
                div()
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
                    .child(div().w(px(16.)).flex_shrink_0().children(
                        match (item.engine, item.icon) {
                            (Some(kind), _) => Some(kind_glyph(kind, 14., MUTED, false)),
                            (None, Some(glyph)) => Some(icon(glyph, 14., MUTED).into_any_element()),
                            _ => None,
                        },
                    ))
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

fn lrow(label: &'static str, content: AnyElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(130.))
                .flex_shrink_0()
                .text_color(rgb(MUTED))
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(content))
}

fn hint(text: &'static str) -> Div {
    hint_wide(text.to_owned())
}

fn hint_wide(text: String) -> Div {
    div()
        .flex()
        .gap_2()
        .child(div().w(px(130.)).flex_shrink_0())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(rgb(FAINT))
                .child(text),
        )
}

fn section(title: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(title)
}
