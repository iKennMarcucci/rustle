use super::*;

#[test]
fn generators_run_in_the_folder_and_read_builtin_files() {
    let folder = std::env::temp_dir().join(format!("rustle-generators-{}", std::process::id()));
    fs_setup(&folder);
    let printed = run(
        &script(&[
            "/bin/sh",
            "-c",
            "pwd -P; echo $GIT_OPTIONAL_LOCKS; printenv PATH",
        ]),
        &folder,
        &folder,
        Some("/usr/bin:/bin"),
    );
    let lines: Vec<&str> = printed.lines().collect();
    assert!(lines[0].ends_with(&format!("rustle-generators-{}", std::process::id())));
    assert_eq!(&lines[1..], ["0", "/usr/bin:/bin"]);
    assert_eq!(
        &*run(&script(&[SSH_HOSTS]), &folder, &folder, None),
        "Host web\n"
    );
    assert_eq!(
        &*run(&script(&[MAKE_TARGETS]), &folder, &folder, None),
        "build:\n"
    );
    assert_eq!(
        &*run(
            &script(&["/bin/sh", "-c", "exit 1"]),
            &folder,
            &folder,
            None
        ),
        ""
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

fn fs_setup(folder: &Path) {
    std::fs::create_dir_all(folder.join(".ssh")).unwrap();
    std::fs::write(folder.join(".ssh/config"), "Host web\n").unwrap();
    std::fs::write(folder.join("Makefile"), "build:\n").unwrap();
}
