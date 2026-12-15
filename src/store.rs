//! Project folder persistence (`~/DBCraftProjects/default`) and git helpers.

use crate::db::{DataSource, Limits, SavePassword};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub row_limit: usize,
    pub timeout_secs: u64,
    pub font_size: f32,
    pub show_column_types: bool,
    pub show_system_tables: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            row_limit: 500,
            timeout_secs: 10,
            font_size: 13.,
            show_column_types: true,
            show_system_tables: false,
        }
    }
}

impl Settings {
    pub fn limits(&self) -> Limits {
        Limits {
            row_limit: self.row_limit,
            timeout_secs: self.timeout_secs,
        }
    }
}

pub fn project_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
        .join("DBCraftProjects")
        .join("default")
}

pub fn load_sources(dir: &Path) -> Vec<DataSource> {
    let sources: Vec<DataSource> = fs::read_to_string(dir.join("datasources.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if sources.is_empty() {
        vec![DataSource::demo()]
    } else {
        sources
    }
}

pub fn save_sources(dir: &Path, sources: &[DataSource]) -> Result<(), String> {
    // Only "Forever" passwords reach the disk.
    let stored: Vec<DataSource> = sources
        .iter()
        .map(|source| {
            let mut source = source.clone();
            if source.save_password != SavePassword::Forever {
                source.password.clear();
                source.ssh.secret.clear();
            }
            source
        })
        .collect();
    write_json(dir, "datasources.json", &stored)
}

pub fn load_settings(dir: &Path) -> Settings {
    fs::read_to_string(dir.join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_settings(dir: &Path, settings: &Settings) -> Result<(), String> {
    write_json(dir, "settings.json", settings)
}

fn write_json<T: Serialize + ?Sized>(dir: &Path, name: &str, value: &T) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    write_private(&dir.join(name), &text).map_err(|e| e.to_string())
}

/// Data source files hold passwords, so only the owner may read them.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        // `mode` only applies to new files; tighten ones created by an older version too.
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(text.as_bytes())
}

pub mod git {
    use std::{path::Path, process::Command};

    fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .map_err(|e| format!("git: {e}"))?;
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        if output.status.success() {
            Ok(text(&output.stdout))
        } else {
            let err = text(&output.stderr);
            Err(if err.is_empty() {
                text(&output.stdout)
            } else {
                err
            })
        }
    }

    pub fn is_repo(dir: &Path) -> bool {
        dir.join(".git").exists()
    }

    pub fn branch(dir: &Path) -> Option<String> {
        if !is_repo(dir) {
            return None;
        }
        git(dir, &["symbolic-ref", "--short", "HEAD"])
            .ok()
            .filter(|b| !b.is_empty())
    }

    /// `datasources.json` stores connection passwords and must never be committed.
    fn ignore_secrets(dir: &Path) -> Result<(), String> {
        let path = dir.join(".gitignore");
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        if current.lines().any(|l| l.trim() == "datasources.json") {
            return Ok(());
        }
        let prefix = if current.is_empty() || current.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        std::fs::write(&path, format!("{current}{prefix}datasources.json\n"))
            .map_err(|e| e.to_string())
    }

    pub fn init(dir: &Path) -> Result<String, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        ignore_secrets(dir)?;
        git(dir, &["init", "-b", "main"]).or_else(|_| git(dir, &["init"]))
    }

    pub fn commit_all(dir: &Path, message: &str) -> Result<String, String> {
        ignore_secrets(dir)?;
        git(dir, &["add", "-A"])?;
        if git(dir, &["status", "--porcelain"])?.is_empty() {
            return Ok("Nothing to commit".into());
        }
        git(dir, &["commit", "-m", message]).map(|_| "Committed all changes".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_source_file_is_private_and_not_committed() {
        let dir = temp("secrets");
        let _ = fs::remove_dir_all(&dir);
        let mut source = crate::db::DataSource::blank(2, "pg", crate::db::Kind::Postgres);
        source.password = "hunter2".into();
        save_sources(&dir, &[source]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join("datasources.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        git::init(&dir).unwrap();
        git::commit_all(&dir, "test").unwrap();
        let tracked = std::process::Command::new("git")
            .args(["ls-files"])
            .current_dir(&dir)
            .output()
            .unwrap();
        let tracked = String::from_utf8_lossy(&tracked.stdout);
        assert!(!tracked.contains("datasources.json"), "{tracked}");
        let _ = fs::remove_dir_all(&dir);
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("dbcraft-store-{}-{name}", std::process::id()))
    }

    #[test]
    fn sources_round_trip_and_default_to_demo() {
        let dir = temp("sources");
        assert_eq!(load_sources(&dir), vec![DataSource::demo()]);
        let list = vec![
            DataSource::demo(),
            DataSource {
                id: 2,
                name: "App".into(),
                path: Some("~/app.db".into()),
                read_only: true,
                ..DataSource::demo()
            },
        ];
        save_sources(&dir, &list).unwrap();
        assert_eq!(load_sources(&dir), list);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_fall_back_per_field() {
        let dir = temp("settings");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("settings.json"), r#"{"row_limit": 1000}"#).unwrap();
        let settings = load_settings(&dir);
        assert_eq!((settings.row_limit, settings.timeout_secs), (1000, 10));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn git_init_and_commit() {
        let dir = temp("git");
        fs::create_dir_all(&dir).unwrap();
        assert!(git::branch(&dir).is_none());
        git::init(&dir).unwrap();
        assert_eq!(git::branch(&dir).as_deref(), Some("main"));
        // The first commit records the generated .gitignore, the second has nothing left.
        assert_eq!(git::commit_all(&dir, "x").unwrap(), "Committed all changes");
        assert_eq!(git::commit_all(&dir, "y").unwrap(), "Nothing to commit");
        let _ = fs::remove_dir_all(dir);
    }
}
