/// SSH client using the system `ssh` command for maximum compatibility.
///
/// This shells out to the macOS OpenSSH binary instead of using the russh
/// library, avoiding signature verification bugs in russh 0.48 with
/// Dropbear SSH servers (used by UniFi APs).
///
/// Password authentication is handled via an `expect` script (macOS ships
/// with expect pre-installed as part of the developer tools / Tcl).
use std::process::Stdio;
use tokio::process::Command;

const SSH_PORT: u16 = 22;
const DEFAULT_USERNAME: &str = "ubnt";
const DEFAULT_PASSWORD: &str = "ubnt";
const CONNECT_TIMEOUT_SECS: u64 = 10;

#[derive(Debug)]
pub enum SshError {
    ConnectionRefused(String),
    ConnectionTimeout(String),
    AuthFailed(String),
    CommandFailed(String),
    Other(String),
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshError::ConnectionRefused(msg) => write!(f, "Connection refused: {}", msg),
            SshError::ConnectionTimeout(msg) => write!(f, "Connection timeout: {}", msg),
            SshError::AuthFailed(msg) => write!(f, "Authentication failed: {}", msg),
            SshError::CommandFailed(msg) => write!(f, "Command failed: {}", msg),
            SshError::Other(msg) => write!(f, "SSH error: {}", msg),
        }
    }
}

/// Execute set-inform on an AP via SSH using the system ssh + expect.
/// Uses factory-default credentials unless a custom password is provided.
pub async fn set_inform(
    ip: &str,
    inform_url: &str,
    custom_password: Option<&str>,
) -> Result<String, SshError> {
    // The URL is put into a shell command on the AP: only the expected shape is allowed.
    if !crate::validate::is_valid_inform_url(inform_url) {
        return Err(SshError::Other(format!("Refusing unexpected inform URL: {:?}", inform_url)));
    }
    let password = custom_password.unwrap_or(DEFAULT_PASSWORD);
    // Try multiple command paths — on some firmware versions set-inform
    // isn't in PATH. The mca-cli-op command is the standard way on managed APs.
    let ssh_command = format!(
        "set-inform {url} 2>/dev/null || mca-cli-op set-inform {url} 2>/dev/null || /usr/bin/mca-cli-op set-inform {url} 2>/dev/null || syswrapper.sh set-inform {url} 2>/dev/null || /usr/bin/syswrapper.sh set-inform {url}",
        url = inform_url
    );

    log::info!("Connecting to {} via system SSH (expect)...", ip);

    // Build an expect script that handles SSH password authentication.
    // macOS ships with expect as part of Tcl (/usr/bin/expect).
    //
    // The host, the remote command and the password are NOT written into the script:
    // Tcl would expand `$` and `[...]` inside them. They are passed in environment
    // variables and read with $env(...), whose values Tcl uses as-is. `send --` stops
    // a password that starts with "-" being read as an option.
    let expect_script = format!(
        r#"#!/usr/bin/expect -f
set timeout {timeout}
spawn ssh -o StrictHostKeyChecking=no \
    -o UserKnownHostsFile=/dev/null \
    -o PubkeyAuthentication=no \
    -o HostKeyAlgorithms=+ssh-rsa \
    -o PubkeyAcceptedAlgorithms=+ssh-rsa \
    -o ConnectTimeout={timeout} \
    -p {port} \
    -l {user} \
    -- $env(VIVASPOT_SSH_HOST) $env(VIVASPOT_SSH_COMMAND)

expect {{
    "assword:" {{
        send -- "$env(VIVASPOT_SSH_PASSWORD)\r"
        expect {{
            "assword:" {{
                puts stderr "AUTH_FAILED"
                exit 1
            }}
            eof {{
                catch wait result
                exit [lindex $result 3]
            }}
        }}
    }}
    "Connection refused" {{
        puts stderr "CONNECTION_REFUSED"
        exit 1
    }}
    timeout {{
        puts stderr "CONNECTION_TIMEOUT"
        exit 1
    }}
    eof {{
        catch wait result
        exit [lindex $result 3]
    }}
}}
"#,
        timeout = CONNECT_TIMEOUT_SECS,
        port = SSH_PORT,
        user = DEFAULT_USERNAME,
    );

    // Write the script to a new temp file only this user can read, with a unique
    // name so runs can't collide and nothing pre-existing is reused.
    let script_path = write_private_temp_script(&expect_script)
        .map_err(|e| SshError::Other(format!("Failed to write expect script: {}", e)))?;

    // Run the expect script
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(CONNECT_TIMEOUT_SECS + 10),
        Command::new("expect")
            .arg("-f")
            .arg(&script_path)
            .env("VIVASPOT_SSH_HOST", ip)
            .env("VIVASPOT_SSH_COMMAND", &ssh_command)
            .env("VIVASPOT_SSH_PASSWORD", password)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await;

    // Clean up whether or not it worked
    let _ = tokio::fs::remove_file(&script_path).await;

    let output = result
        .map_err(|_| SshError::ConnectionTimeout(format!("Timed out connecting to {}", ip)))?
        .map_err(|e| SshError::Other(format!("Failed to run expect: {}", e)))?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    log::info!("expect stdout: {}", stdout.trim());
    log::info!("expect stderr: {}", stderr.trim());

    if !output.status.success() {
        if stderr.contains("AUTH_FAILED") || stdout.contains("Permission denied") {
            return Err(SshError::AuthFailed(format!(
                "Authentication failed for {} — password may have been changed from factory default",
                ip,
            )));
        }
        if stderr.contains("CONNECTION_REFUSED") || stdout.contains("Connection refused") {
            return Err(SshError::ConnectionRefused(format!(
                "Connection refused at {}",
                ip,
            )));
        }
        if stderr.contains("CONNECTION_TIMEOUT") || stdout.contains("timed out") {
            return Err(SshError::ConnectionTimeout(format!(
                "Timed out connecting to {}",
                ip,
            )));
        }

        let combined = format!("{}\n{}", stdout.trim(), stderr.trim());
        return Err(SshError::Other(format!(
            "Failed to connect to {}: {}",
            ip,
            combined.trim(),
        )));
    }

    // Filter out expect's echoed output (the spawn line, password prompt, etc.)
    // The actual set-inform output is what comes after the password was sent.
    let useful_output: String = stdout
        .lines()
        .filter(|line| {
            !line.starts_with("spawn ")
                && !line.contains("assword:")
                && !line.contains("Warning: Permanently added")
                && !line.trim().is_empty()
        })
        .collect::<Vec<_>>()
        .join("\n");

    log::info!("set-inform result: {}", useful_output.trim());

    // The expect script exits with ssh's status, which is the command chain's.
    crate::inform_result::interpret(&useful_output, output.status.code().map(|c| c as u32)).map_err(SshError::CommandFailed)
}

/// Create a new file in the temp directory with a unique name, readable and writable
/// only by this user (0600 on Unix), and write `contents` to it. `create_new` refuses
/// to open a file (or symlink) that is already there.
fn write_private_temp_script(contents: &str) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir();

    for _ in 0..16 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(
            "vivaspot_ssh_{}_{}_{}.exp",
            std::process::id(),
            nanos,
            n
        ));

        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                file.write_all(contents.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not create a unique temp file",
    ))
}
