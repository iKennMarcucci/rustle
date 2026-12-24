use std::process::Command;

use rustle_remote::{ReadProblem, ReadProblemKind};

use super::*;

#[test]
fn an_included_file_that_others_can_change_is_reported() {
    let home = scratch("exposed");
    let ssh = home.join(".ssh");
    fs::create_dir_all(&ssh).unwrap();
    fs::write(ssh.join("config"), "Include work\nHost web\n").unwrap();
    let included = ssh.join("work");
    fs::write(&included, "Host db\n").unwrap();
    let read = || read_config(PLATFORM, &ssh.join("config"), &home, &DiskConfig);
    assert_eq!(read().problems, []);
    let granted = Command::new("icacls.exe")
        .arg(&included)
        .args(["/grant", "*S-1-1-0:M"])
        .output()
        .unwrap();
    assert!(granted.status.success(), "{granted:?}");
    let accounts = config_writers(&included).join(", ");
    assert!(!accounts.is_empty());
    assert_eq!(
        read().problems,
        [ReadProblem {
            file: included,
            kind: ReadProblemKind::Exposed(accounts),
        }]
    );
    assert_eq!(read().hosts.len(), 2);
    fs::remove_dir_all(&home).ok();
}
