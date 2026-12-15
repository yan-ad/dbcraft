//! Transport helpers shared by the drivers: TLS settings and SSH tunnels.

use crate::db::{ConnType, DataSource, Ssh, SshAuth, Ssl};
use std::{
    collections::HashMap,
    io::Read,
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

/// `~/` expansion for the file fields of the dialog.
pub fn expand(path: &str) -> PathBuf {
    let path = path.trim();
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

fn read(path: &str, what: &str) -> Result<Vec<u8>, String> {
    std::fs::read(expand(path)).map_err(|e| format!("Cannot read the {what} \"{path}\": {e}"))
}

/// A TLS connector following the SSL tab: trust is checked only in the Verify modes, like
/// DataGrip's "Require".
pub fn tls_connector(source: &DataSource) -> Result<native_tls::TlsConnector, String> {
    let mut builder = native_tls::TlsConnector::builder();
    match source.ssl {
        Ssl::VerifyFull => {}
        Ssl::VerifyCa => {
            builder.danger_accept_invalid_hostnames(true);
        }
        _ => {
            builder
                .danger_accept_invalid_certs(true)
                .danger_accept_invalid_hostnames(true);
        }
    }
    if !source.ca_file.trim().is_empty() {
        let pem = read(&source.ca_file, "CA file")?;
        let cert = native_tls::Certificate::from_pem(&pem)
            .map_err(|e| format!("The CA file is not a PEM certificate: {e}"))?;
        builder.add_root_certificate(cert);
    }
    if let Some((cert, key)) = client_identity(source)? {
        let identity = native_tls::Identity::from_pkcs8(&cert, &key).map_err(|e| {
            format!(
                "The client certificate or key is not usable (PEM, unencrypted PKCS#8 key): {e}"
            )
        })?;
        builder.identity(identity);
    }
    builder.build().map_err(|e| e.to_string())
}

/// The client certificate and key as PEM bytes, when both are configured.
pub type Pem = (Vec<u8>, Vec<u8>);

pub fn client_identity(source: &DataSource) -> Result<Option<Pem>, String> {
    let (cert, key) = (source.client_cert.trim(), source.client_key.trim());
    if cert.is_empty() && key.is_empty() {
        return Ok(None);
    }
    if cert.is_empty() || key.is_empty() {
        return Err("Set both the client certificate file and the client key file.".into());
    }
    Ok(Some((
        read(cert, "client certificate")?,
        read(key, "client key")?,
    )))
}

/// Case-insensitive `*` / `?` wildcard match, for the object filter.
pub fn glob(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let (mut p, mut t) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

/// A running `ssh -L` process forwarding a local port to the database.
pub struct Tunnel {
    child: Child,
    pub port: u16,
    askpass: Option<PathBuf>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(path) = &self.askpass {
            let _ = std::fs::remove_file(path);
        }
    }
}

static TUNNELS: Mutex<Option<HashMap<u64, Tunnel>>> = Mutex::new(None);

pub fn keep_tunnel(id: u64, tunnel: Tunnel) {
    let mut guard = TUNNELS.lock().unwrap_or_else(|e| e.into_inner());
    guard.get_or_insert_with(HashMap::new).insert(id, tunnel);
}

pub fn close_tunnel(id: u64) {
    if let Some(map) = TUNNELS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        map.remove(&id);
    }
}

pub fn close_all_tunnels() {
    *TUNNELS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The source as the driver should see it: through the tunnel when there is one.
pub fn through(source: &DataSource, tunnel: Option<&Tunnel>) -> DataSource {
    let mut effective = source.clone();
    if let Some(tunnel) = tunnel {
        effective.host = "127.0.0.1".into();
        effective.port = tunnel.port;
        effective.conn_type = ConnType::Default;
        effective.url.clear();
    }
    effective
}

fn askpass_script() -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::temp_dir().join(format!(
        "dbcraft-askpass-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let unique = path.with_extension(format!("{:x}", rand_suffix()));
    std::fs::write(
        &unique,
        "#!/bin/sh\nprintf '%s\\n' \"$DBCRAFT_SSH_SECRET\"\n",
    )
    .map_err(|e| e.to_string())?;
    std::fs::set_permissions(&unique, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| e.to_string())?;
    Ok(unique)
}

fn rand_suffix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// Starts the SSH tunnel of the SSH/SSL tab, if enabled.
pub fn tunnel_for(source: &DataSource) -> Result<Option<Tunnel>, String> {
    let ssh: &Ssh = &source.ssh;
    if !ssh.enabled || !source.kind.is_remote() {
        return Ok(None);
    }
    if ssh.host.trim().is_empty() {
        return Err("SSH tunnel: the SSH host is empty.".into());
    }
    let target_host = if source.host.is_empty() {
        "localhost"
    } else {
        &source.host
    };
    let target_port = if source.port == 0 {
        source.kind.default_port()
    } else {
        source.port
    };
    let local = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| e.to_string())?
        .port();
    let mut command = Command::new("ssh");
    command
        .arg("-N")
        .args(["-o", "ExitOnForwardFailure=yes"])
        .args(["-o", "StrictHostKeyChecking=accept-new"])
        .args(["-o", "ServerAliveInterval=30"])
        .args(["-o", "ConnectTimeout=15"])
        .arg("-L")
        .arg(format!("127.0.0.1:{local}:{target_host}:{target_port}"))
        .args(["-p", &ssh.port.to_string()]);
    if !ssh.user.trim().is_empty() {
        command.args(["-l", ssh.user.trim()]);
    }
    let mut askpass = None;
    match ssh.auth {
        SshAuth::Agent => {
            command.args(["-o", "BatchMode=yes"]);
        }
        SshAuth::Key => {
            if !ssh.key_file.trim().is_empty() {
                command.arg("-i").arg(expand(&ssh.key_file));
                command.args(["-o", "IdentitiesOnly=yes"]);
            }
            if ssh.secret.is_empty() {
                command.args(["-o", "BatchMode=yes"]);
            }
        }
        SshAuth::Password => {
            command.args([
                "-o",
                "PreferredAuthentications=password,keyboard-interactive",
            ]);
            command.args(["-o", "NumberOfPasswordPrompts=1"]);
        }
    }
    if !ssh.secret.is_empty() && ssh.auth != SshAuth::Agent {
        let script = askpass_script()?;
        command
            .env("SSH_ASKPASS", &script)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DBCRAFT_SSH_SECRET", &ssh.secret);
        askpass = Some(script);
    }
    command
        .arg(ssh.host.trim())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let child = command
        .spawn()
        .map_err(|e| format!("SSH tunnel: cannot run ssh: {e}"))?;
    let mut tunnel = Tunnel {
        child,
        port: local,
        askpass,
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(Some(status)) = tunnel.child.try_wait() {
            let mut message = String::new();
            if let Some(mut err) = tunnel.child.stderr.take() {
                let _ = err.read_to_string(&mut message);
            }
            let message = message.trim();
            return Err(format!(
                "SSH tunnel failed ({status}){}",
                if message.is_empty() {
                    String::new()
                } else {
                    format!(": {message}")
                }
            ));
        }
        if TcpStream::connect_timeout(
            &format!("127.0.0.1:{local}").parse().unwrap(),
            Duration::from_millis(200),
        )
        .is_ok()
        {
            return Ok(Some(tunnel));
        }
        if Instant::now() > deadline {
            return Err("SSH tunnel: timed out waiting for the connection.".into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn glob_patterns() {
        assert!(glob("user*", "users"));
        assert!(glob("*_log", "audit_log"));
        assert!(glob("a?c", "ABC"));
        assert!(!glob("user*", "account"));
        assert!(glob("*", ""));
    }
}
