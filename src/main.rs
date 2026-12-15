mod dialogs;
mod theme;
mod ui;
mod workspace;

use gpui_kit::{component::TitleBar, *};
use std::borrow::Cow;
use workspace::Workspace;

// Icons beyond gpui-kit's default component bundle.
gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Database,
        Table2,
        Columns3,
        KeyRound,
        Layers,
        GitBranch,
        FileCode,
        Hash,
        X,
        ListTree,
        CodeXml,
        Plug,
        Keyboard,
        Minus,
        Moon,
        Globe,
        BookOpen,
        Download,
        Trash,
        Crosshair,
        ChevronsDownUp,
        Unplug,
        Link,
        Leaf,
        Zap,
        ChevronLeft,
        Undo2,
        Check
    ]
);

/// Full-colour engine logos, drawn as images rather than tinted icons.
fn brand_logo(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "brand/postgres.svg" => include_bytes!("../assets/brand/postgres.svg"),
        "brand/mysql.svg" => include_bytes!("../assets/brand/mysql.svg"),
        "brand/mongodb.svg" => include_bytes!("../assets/brand/mongodb.svg"),
        "brand/redis.svg" => include_bytes!("../assets/brand/redis.svg"),
        _ => return None,
    })
}

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = brand_logo(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

/// `secondary-` needs an OS hint that `KeyBinding::new` does not pass, so spell it out.
#[cfg(target_os = "macos")]
macro_rules! key {
    ($keys:literal) => {
        concat!("cmd-", $keys)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! key {
    ($keys:literal) => {
        concat!("ctrl-", $keys)
    };
}

fn main() {
    application().with_assets(AppAssets).run(|cx| {
        init(cx);
        theme::apply(cx);
        cx.bind_keys([
            KeyBinding::new(key!("enter"), workspace::RunQuery, None),
            KeyBinding::new(key!("t"), workspace::NewConsole, None),
            KeyBinding::new(key!("w"), workspace::CloseTab, None),
            KeyBinding::new(key!("1"), workspace::ToggleExplorer, None),
            KeyBinding::new(key!("q"), workspace::Quit, None),
            KeyBinding::new(key!("shift-a"), workspace::SearchEverywhere, None),
            KeyBinding::new(key!(","), workspace::OpenSettings, None),
            KeyBinding::new(key!("r"), workspace::RefreshSelected, None),
            KeyBinding::new(key!(";"), workspace::OpenProperties, None),
            KeyBinding::new(key!("shift-l"), workspace::NewConsole, None),
            KeyBinding::new("escape", workspace::Cancel, None),
        ]);
        cx.on_action(|_: &workspace::Quit, cx| cx.quit());
        cx.on_app_quit(|_| async { dbcraft::net::close_all_tunnels() })
            .detach();
        let base = TitleBar::window_options();
        open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1400.), px(900.)),
                    cx,
                ))),
                window_min_size: Some(size(px(960.), px(640.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("DBCraft".into()),
                    traffic_light_position: Some(point(px(14.), px(14.))),
                    ..TitleBar::title_bar_options()
                }),
                ..base
            },
            cx,
            |window, cx| cx.new(|cx| Workspace::new(window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
