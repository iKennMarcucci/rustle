use std::io::Write;

fn main() {
    let program = std::env::current_exe().unwrap_or_default();
    let name = program.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let words: Vec<String> = std::iter::once(name.clone()).chain(std::env::args().skip(1)).collect();
    if let Some(path) = std::env::var_os("PROBE_LOG") {
        let file = std::fs::OpenOptions::new().append(true).create(true).open(path);
        if let Ok(mut file) = file {
            let _ = file.write_all(format!("{}\n", words.join("\u{1f}")).as_bytes());
        }
    }
    std::process::exit(i32::from(name.starts_with("bad")));
}
