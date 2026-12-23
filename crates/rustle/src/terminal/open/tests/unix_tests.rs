use std::os::unix::fs::{PermissionsExt, symlink};

use super::super::*;

fn shown(path: &Path) -> Option<PathBuf> {
    shown_file(path.to_str().unwrap())
}

#[test]
fn folders_and_documents_open_and_programs_never_do() {
    let root = std::env::temp_dir().join(format!("rustle-open-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let folder = root.join("notes");
    let bundle = root.join("Tool.app");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(&bundle).unwrap();
    let document = root.join("a b.txt");
    fs::write(&document, "x").unwrap();
    let from_usb = root.join("report.txt");
    fs::write(&from_usb, "x").unwrap();
    fs::set_permissions(&from_usb, fs::Permissions::from_mode(0o755)).unwrap();
    let program = root.join("tool");
    fs::write(&program, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let settings = root.join("x.terminal");
    fs::write(&settings, "x").unwrap();
    for (link, target) in [
        ("to-document", &document),
        ("to-program.txt", &program),
        ("to-bundle", &bundle),
        ("to-settings.txt", &settings),
    ] {
        symlink(target, root.join(link)).unwrap();
    }
    assert_eq!(shown(&document), Some(document.clone()));
    assert_eq!(shown(&from_usb), Some(from_usb.clone()));
    assert_eq!(shown(&folder), Some(folder.clone()));
    assert_eq!(
        shown(&root.join("to-document")),
        Some(root.join("to-document"))
    );
    for refused in [
        program,
        bundle,
        settings,
        root.join("to-program.txt"),
        root.join("to-bundle"),
        root.join("to-settings.txt"),
        root.join("missing"),
    ] {
        assert_eq!(shown(&refused), None, "{refused:?}");
    }
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn links_with_this_computers_name_are_local() {
    let host = host_name().unwrap();
    assert!(!host.is_empty());
    let link = format!("file://{host}/etc/hosts");
    assert_eq!(
        link_target(PLATFORM, &link, Some(&host)),
        LinkTarget::File("/etc/hosts".to_string())
    );
    assert_eq!(shown_file("/etc/hosts"), Some(PathBuf::from("/etc/hosts")));
    assert_eq!(shown_file("/bin/ls"), None);
}
