use super::*;

#[test]
fn folders_are_listed_once_until_they_change() {
    let folder = std::env::temp_dir().join(format!("rustle-files-{}", std::process::id()));
    fs::create_dir_all(folder.join("src")).unwrap();
    fs::write(folder.join("main.rs"), "x").unwrap();
    std::os::unix::fs::symlink(folder.join("src"), folder.join("link")).unwrap();
    let cache = FileCache::default();
    let first = cache.list(&folder);
    let mut names: Vec<(String, bool)> = first
        .iter()
        .map(|entry| (entry.name.clone(), entry.folder))
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            ("link".to_string(), true),
            ("main.rs".to_string(), false),
            ("src".to_string(), true),
        ]
    );
    assert!(Arc::ptr_eq(&first, &cache.list(&folder)));
    assert!(cache.list(&folder.join("missing")).is_empty());
    let commands = Commands::default();
    let outputs = Outputs::default();
    let sources = AppSources {
        commands: &commands,
        files: &cache,
        outputs: &outputs,
        cwd: &folder,
        git_root: None,
    };
    let request = Request {
        text: "cat ma",
        cursor: 6,
        cwd: &folder,
        home: &folder,
        comments: true,
    };
    let completion = complete(&request, &sources).unwrap();
    assert_eq!(completion.items[0].kind, Kind::File);
    assert_eq!(completion.items[0].insert, "main.rs ");
    fs::remove_dir_all(&folder).unwrap();
}
