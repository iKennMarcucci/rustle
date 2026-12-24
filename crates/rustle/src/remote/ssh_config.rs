use std::ffi::OsString;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use rustle_core::path_style;
use rustle_remote::{
    ConfigFs, ConfigHost, ConfigHosts, ConfigRead, ReadProblem, ReadProblemKind, read_config,
};

use crate::SSH_CONFIG_VARIABLE;
use crate::platform::{PLATFORM, config_writers, home_dir};

pub struct DiskConfig;

impl ConfigFs for DiskConfig {
    fn read(&self, path: &Path, limit: usize) -> ConfigRead {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return ConfigRead::Missing,
            Err(error) => return ConfigRead::Failed(error.to_string()),
        };
        let mut bytes = Vec::new();
        let most = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
        if let Err(error) = file.take(most).read_to_end(&mut bytes) {
            return ConfigRead::Failed(error.to_string());
        }
        if bytes.len() > limit {
            return ConfigRead::TooLarge;
        }
        ConfigRead::Text(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn list(&self, dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        files
    }
}

/// Picks the ssh config file the Control tab lists.
///
/// # Arguments
/// * `variable` - The value of the test hook variable, if set.
/// * `home` - The home folder.
///
/// # Returns
/// The hook's file when it is set and not empty, else `~/.ssh/config`.
pub fn config_root(variable: Option<OsString>, home: &Path) -> PathBuf {
    variable
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".ssh").join("config"))
}

/// Reads the user's ssh config from disk, following its includes.
///
/// # Returns
/// The listed aliases, what could not be read and who keeps ssh from accepting the file.
pub fn read_ssh_config() -> ConfigHosts {
    let home = home_dir();
    let root = config_root(std::env::var_os(SSH_CONFIG_VARIABLE), &home);
    let mut config = read_config(PLATFORM, &root, &home, &DiskConfig);
    let writers = config_writers(&root);
    if !writers.is_empty() {
        config.problems.push(ReadProblem {
            file: root,
            kind: ReadProblemKind::Exposed(writers.join(", ")),
        });
    }
    config
}

/// Writes a config entry's second line: the parts of `user@hostname:port` the file sets.
///
/// # Arguments
/// * `entry` - The entry.
///
/// # Returns
/// The line, empty when the file sets none of them.
pub fn config_line(entry: &ConfigHost) -> String {
    let mut line = String::new();
    if let Some(user) = &entry.user {
        line.push_str(user);
        line.push('@');
    }
    let hostname = entry.hostname.as_deref().unwrap_or(&entry.alias);
    match &entry.port {
        Some(port) if hostname.contains(':') => line.push_str(&format!("[{hostname}]:{port}")),
        Some(port) => line.push_str(&format!("{hostname}:{port}")),
        None if line.is_empty() && entry.hostname.is_none() => {}
        None => line.push_str(hostname),
    }
    line
}

/// Shortens a path under the home folder to start with `~`.
///
/// # Arguments
/// * `path` - The path.
/// * `home` - The home folder.
///
/// # Returns
/// `~/…` for a path inside the home folder, else the path as is.
pub fn tilde_path(path: &Path, home: &Path) -> String {
    path_style::shorten_home(PLATFORM, &path.to_string_lossy(), &home.to_string_lossy())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::fs;

    fn entry(alias: &str) -> ConfigHost {
        ConfigHost {
            alias: alias.into(),
            hostname: None,
            user: None,
            port: None,
            identity: None,
            jump: None,
            file: PathBuf::from("/x"),
            line: 1,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rustle-ssh-config-{name}-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_root_is_the_hook_file_when_set_else_the_users_config() {
        let home = Path::new("/Users/someone");
        assert_eq!(
            config_root(None, home),
            PathBuf::from("/Users/someone/.ssh/config")
        );
        assert_eq!(
            config_root(Some(OsString::new()), home),
            PathBuf::from("/Users/someone/.ssh/config")
        );
        assert_eq!(
            config_root(Some(OsString::from("/tmp/lab/ssh_config")), home),
            PathBuf::from("/tmp/lab/ssh_config")
        );
    }

    #[test]
    fn the_second_line_shows_what_the_file_sets() {
        let mut host = entry("prod");
        assert_eq!(config_line(&host), "");
        host.port = Some("2222".into());
        assert_eq!(config_line(&host), "prod:2222");
        host.hostname = Some("10.0.0.5".into());
        host.user = Some("deploy".into());
        assert_eq!(config_line(&host), "deploy@10.0.0.5:2222");
        host.port = None;
        assert_eq!(config_line(&host), "deploy@10.0.0.5");
        host.hostname = None;
        assert_eq!(config_line(&host), "deploy@prod");
        host.hostname = Some("fe80::1".into());
        host.port = Some("22".into());
        assert_eq!(config_line(&host), "deploy@[fe80::1]:22");
    }

    #[test]
    fn paths_under_home_start_with_a_tilde() {
        let home = Path::new("/Users/someone");
        assert_eq!(
            tilde_path(Path::new("/Users/someone/.ssh/config"), home),
            "~/.ssh/config"
        );
        assert_eq!(tilde_path(Path::new("/etc/ssh/x"), home), "/etc/ssh/x");
        assert_eq!(tilde_path(home, home), "/Users/someone");
    }

    #[test]
    fn the_disk_reader_reports_missing_large_and_unreadable_files() {
        let dir = scratch("read");
        let file = dir.join("config");
        assert_eq!(DiskConfig.read(&file, 10), ConfigRead::Missing);
        fs::write(&file, "Host a\n").unwrap();
        assert_eq!(
            DiskConfig.read(&file, 10),
            ConfigRead::Text("Host a\n".into())
        );
        assert_eq!(
            DiskConfig.read(&file, 7),
            ConfigRead::Text("Host a\n".into())
        );
        assert_eq!(DiskConfig.read(&file, 6), ConfigRead::TooLarge);
        assert!(matches!(DiskConfig.read(&dir, 10), ConfigRead::Failed(_)));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_disk_lister_returns_sorted_files_only() {
        let dir = scratch("list");
        fs::write(dir.join("b"), "").unwrap();
        fs::write(dir.join("a"), "").unwrap();
        fs::create_dir(dir.join("c")).unwrap();
        assert_eq!(DiskConfig.list(&dir), [dir.join("a"), dir.join("b")]);
        assert!(DiskConfig.list(&dir.join("missing")).is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn includes_are_read_from_disk_relative_to_the_ssh_folder() {
        let home = scratch("home");
        let ssh = home.join(".ssh");
        fs::create_dir_all(ssh.join("conf.d")).unwrap();
        fs::write(
            ssh.join("config"),
            "Include conf.d/*\nHost web\n  HostName 10.0.0.5\n",
        )
        .unwrap();
        fs::write(ssh.join("conf.d").join("work"), "Host db\n  User admin\n").unwrap();
        let read = read_config(PLATFORM, &ssh.join("config"), &home, &DiskConfig);
        let aliases: Vec<&str> = read.hosts.iter().map(|host| host.alias.as_str()).collect();
        assert_eq!(aliases, ["db", "web"]);
        assert!(read.problems.is_empty());
        fs::remove_dir_all(&home).ok();
    }
}
