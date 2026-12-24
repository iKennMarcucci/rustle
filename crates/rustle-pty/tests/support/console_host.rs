use std::sync::Once;

/// Puts the pinned console host beside the test program, where Rustle looks for it.
pub fn bring_console_host() {
    static HOST: Once = Once::new();
    HOST.call_once(|| {
        let tests = std::env::current_exe().unwrap();
        let host = tests
            .ancestors()
            .skip(2)
            .map(|folder| folder.join("conpty"))
            .find(|folder| folder.is_dir())
            .expect("run `cargo xtask fetch-conpty` first");
        for version in std::fs::read_dir(host).unwrap().flatten() {
            let place = tests.with_file_name("conpty").join(version.file_name());
            std::fs::create_dir_all(&place).unwrap();
            for file in std::fs::read_dir(version.path()).unwrap().flatten() {
                let copy = place.join(file.file_name());
                if !copy.is_file() {
                    std::fs::copy(file.path(), copy).unwrap();
                }
            }
        }
    });
}
