use std::fs;
use std::net::{TcpListener, TcpStream};
use std::os::windows::fs::symlink_dir;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use rustle_core::shell::encode_hex;
use rustle_windows::{random_bytes, ssh_program};

use crate::pc::desktop::wait_for;
use crate::util::{XResult, io_context, output};

const START: Duration = Duration::from_secs(20);
const NOBODY: &str = r"\\192.0.2.1\keys";
const START_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
New-LocalUser $env:SUITE_USER -Password (ConvertTo-SecureString $env:SUITE_PASSWORD -AsPlainText -Force) | Out-Null
foreach ($name in 'hostkey', 'authorized_keys') {
  $file = Join-Path $env:SUITE_ROOT $name
  takeown.exe /a /f $file | Out-Null
  icacls.exe $file /inheritance:r /remove:g $env:USERNAME /grant 'SYSTEM:F' 'Administrators:F' | Out-Null
}
icacls.exe (Join-Path $env:SUITE_ROOT 'proofs') /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
$server = "$env:SystemRoot\System32\OpenSSH\sshd.exe"
$action = New-ScheduledTaskAction -Execute $server -Argument "-D -f `"$env:SUITE_ROOT\sshd_config`" -E `"$env:SUITE_ROOT\sshd.log`""
Register-ScheduledTask -TaskName $env:SUITE_USER -Action $action -User SYSTEM -RunLevel Highest | Out-Null
Start-ScheduledTask $env:SUITE_USER
"#;
const STOP_SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
Stop-ScheduledTask $env:SUITE_USER
Unregister-ScheduledTask $env:SUITE_USER -Confirm:$false
Get-CimInstance Win32_Process -Filter "Name = 'sshd.exe'" | Where-Object { $_.CommandLine -like "*$env:SUITE_ROOT*" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Get-CimInstance Win32_UserProfile | Where-Object { $_.LocalPath -like "*\$env:SUITE_USER" } | Remove-CimInstance
Remove-LocalUser $env:SUITE_USER
exit 0
"#;
const HIDE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$folder = "$env:SystemRoot\System32\OpenSSH"
foreach ($place in $folder, "$folder\ssh.exe") {
  takeown.exe /a /f $place | Out-Null
  icacls.exe $place /grant 'Administrators:F' | Out-Null
}
Rename-Item "$folder\ssh.exe" 'ssh.away'
"#;
const SHOW_SCRIPT: &str = r#"
Rename-Item "$env:SystemRoot\System32\OpenSSH\ssh.away" 'ssh.exe'
"#;
const EXPOSE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
icacls.exe (Join-Path $env:SUITE_ROOT 'id_suite') /grant '*S-1-5-32-545:R' | Out-Null
"#;

pub struct Server {
    pub root: PathBuf,
    pub user: String,
    pub password: String,
    pub passphrase: String,
    pub ports: [u16; 2],
}

pub struct Hidden<'a>(&'a Server);

impl Server {
    /// Makes a user and a key for this run and starts the ssh server of Windows for them on two free ports.
    ///
    /// # Returns
    /// The server; dropping it removes everything again.
    ///
    /// # Errors
    /// Returns an error when Windows does not allow it, as without administrator rights.
    pub fn start() -> XResult<Self> {
        let nonce = fresh()?;
        let server = Self {
            root: std::env::temp_dir().join(format!("rustle server {nonce}")),
            user: format!("rustle-{}", &nonce[..8]),
            password: format!("Pw-{}", fresh()?),
            passphrase: format!("phrase {}", fresh()?),
            ports: [free_port()?, free_port()?],
        };
        let folder = server.root.to_string_lossy().replace('\\', "/");
        fs::create_dir_all(server.root.join("proofs")).map_err(io_context("create a folder"))?;
        server.make_key("hostkey", "")?;
        server.make_key("id_suite", &server.passphrase)?;
        fs::copy(
            server.root.join("id_suite.pub"),
            server.root.join("authorized_keys"),
        )
        .map_err(io_context("copy the public key"))?;
        let [first, second] = server.ports;
        server.write(
            "sshd_config",
            &format!(
                "Port {first}\nPort {second}\nListenAddress 127.0.0.1\nHostKey \"{folder}/hostkey\"\nPidFile \"{folder}/sshd.pid\"\nAuthorizedKeysFile \"{folder}/authorized_keys\"\nStrictModes no\nPasswordAuthentication yes\nKbdInteractiveAuthentication no\nLogLevel VERBOSE\n"
            ),
        )?;
        server.write(
            "ssh_config",
            &format!(
                "Host staging\n  HostName 127.0.0.1\n  Port {second}\n  User deploy\n\nHost *\n  UserKnownHostsFile \"{folder}/known_hosts\"\n  GlobalKnownHostsFile \"{folder}/none\"\n  IdentityAgent none\n  UpdateHostKeys no\n"
            ),
        )?;
        server.forget_host_keys()?;
        server.script(START_SCRIPT)?;
        wait_for("starting the ssh server", START, || {
            server
                .ports
                .iter()
                .all(|port| TcpStream::connect(("127.0.0.1", *port)).is_ok())
                .then_some(())
        })?;
        Ok(server)
    }

    /// Returns the ssh settings every connection of the suite uses.
    ///
    /// # Returns
    /// The file.
    pub fn client_config(&self) -> PathBuf {
        self.root.join("ssh_config")
    }

    /// Returns the private key the server accepts for this Windows user.
    ///
    /// # Returns
    /// The file.
    pub fn key(&self) -> PathBuf {
        self.root.join("id_suite")
    }

    /// Makes a folder that looks local but is on a computer that never answers, as a network drive can be.
    ///
    /// # Returns
    /// A key in it.
    ///
    /// # Errors
    /// Returns an error when Windows does not allow it.
    pub fn far_key(&self) -> XResult<PathBuf> {
        let folder = self.root.join("far");
        symlink_dir(NOBODY, &folder).map_err(io_context("link a far folder"))?;
        Ok(folder.join("id_far"))
    }

    /// Returns a file every user may write.
    ///
    /// # Arguments
    /// * `name` - Its name.
    ///
    /// # Returns
    /// The file, which does not exist yet.
    pub fn proof(&self, name: &str) -> PathBuf {
        self.root.join("proofs").join(name)
    }

    /// Lists the files that commands on the server left.
    ///
    /// # Returns
    /// Their names.
    ///
    /// # Errors
    /// Returns an error when the folder cannot be read.
    pub fn proofs(&self) -> XResult<Vec<String>> {
        let entries = fs::read_dir(self.root.join("proofs")).map_err(io_context("list files"))?;
        Ok(entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect())
    }

    /// Makes the client forget every server.
    ///
    /// # Errors
    /// Returns an error when the file cannot be written.
    pub fn forget_host_keys(&self) -> XResult<()> {
        self.write("known_hosts", "")
    }

    /// Makes the client remember another key for the first port, as if the server had been replaced.
    ///
    /// # Errors
    /// Returns an error when the key cannot be made or written.
    pub fn change_host_key(&self) -> XResult<()> {
        self.make_key("otherkey", "")?;
        let public = fs::read_to_string(self.root.join("otherkey.pub"))
            .map_err(io_context("read a public key"))?;
        self.write(
            "known_hosts",
            &format!("[127.0.0.1]:{} {public}", self.ports[0]),
        )
    }

    /// Lets every user of this PC read the private key.
    ///
    /// # Errors
    /// Returns an error when Windows does not allow it.
    pub fn expose_key(&self) -> XResult<()> {
        self.script(EXPOSE_SCRIPT)
    }

    /// Takes the ssh client of Windows away until the answer is dropped.
    ///
    /// # Returns
    /// What brings it back.
    ///
    /// # Errors
    /// Returns an error when Windows does not allow it.
    pub fn hide_client(&self) -> XResult<Hidden<'_>> {
        self.script(HIDE_SCRIPT)?;
        Ok(Hidden(self))
    }

    /// Stops the server and reads what it logged.
    ///
    /// # Returns
    /// The log.
    ///
    /// # Errors
    /// Returns an error when the log cannot be read.
    pub fn log(&self) -> XResult<String> {
        self.script(STOP_SCRIPT)?;
        let bytes = fs::read(self.root.join("sshd.log")).map_err(io_context("read the log"))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn make_key(&self, name: &str, passphrase: &str) -> XResult<()> {
        let generator = ssh_program()
            .ok_or("Windows has no OpenSSH")?
            .with_file_name("ssh-keygen.exe");
        let made = Command::new(generator)
            .args([
                "-q",
                "-t",
                "ed25519",
                "-C",
                "rustle-suite",
                "-N",
                passphrase,
                "-f",
            ])
            .arg(self.root.join(name))
            .status()
            .map_err(io_context("start ssh-keygen"))?;
        made.success()
            .then_some(())
            .ok_or_else(|| format!("could not make {name}"))
    }

    fn write(&self, name: &str, text: &str) -> XResult<()> {
        fs::write(self.root.join(name), text).map_err(io_context(format!("write {name}")))
    }

    /// Runs PowerShell code that finds this run's names in its variables.
    ///
    /// # Arguments
    /// * `code` - The code.
    ///
    /// # Errors
    /// Returns what PowerShell said when it fails.
    fn script(&self, code: &str) -> XResult<()> {
        let mut shell = Command::new("powershell.exe");
        shell
            .args(["-NoProfile", "-NonInteractive", "-Command", code])
            .env("SUITE_ROOT", &self.root)
            .env("SUITE_USER", &self.user)
            .env("SUITE_PASSWORD", &self.password);
        output(&mut shell)
            .map(|_| ())
            .map_err(|error| format!("a script failed: {}", last_lines(&error)))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.script(STOP_SCRIPT);
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Drop for Hidden<'_> {
    fn drop(&mut self) {
        let _ = self.0.script(SHOW_SCRIPT);
    }
}

/// Keeps the end of a long message, which says what went wrong.
///
/// # Arguments
/// * `message` - The message.
///
/// # Returns
/// Its last lines.
fn last_lines(message: &str) -> String {
    let lines: Vec<&str> = message.lines().collect();
    lines[lines.len().saturating_sub(12)..].join("\n")
}

fn fresh() -> XResult<String> {
    random_bytes::<12>()
        .map(|bytes| encode_hex(&bytes))
        .map_err(io_context("draw random bytes"))
}

fn free_port() -> XResult<u16> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(io_context("find a free port"))
}
