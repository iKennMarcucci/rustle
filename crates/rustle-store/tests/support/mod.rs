use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use rustle_core::color::Rgba;
use rustle_core::shell::{MarkerKind, encode_marker};
use rustle_session::{
    CommandRecord, NewSession, PaneKey, PaneRecord, PaneTree, SessionChange, SessionStore,
    SessionUid,
};
use rustle_store::SqliteStore;
use rustle_term::{Block, BlockKind, GridSize, Palette, Terminal, encode_block};

const NONCE: &str = "ffeeddccbbaa99887766554433221100";
pub const MARKER: &str = "QZXMARKERQZX";
static NEXT_ROOT: AtomicUsize = AtomicUsize::new(0);

pub struct Root(pub PathBuf);

impl Root {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustle-store-test-{}-{}",
            std::process::id(),
            NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn uid(seed: u8) -> SessionUid {
    SessionUid::from_bytes([seed; 16])
}

pub fn block(command: &str, output: &str) -> Block {
    let palette = Palette {
        ansi: [Rgba::from_hex(0x808080); 16],
        foreground: Rgba::from_hex(0xE8EAED),
        background: Rgba::from_hex(0x0A0C0F),
        cursor: Rgba::from_hex(0x1597C1),
        link: Rgba::from_hex(0x3DB6E0),
    };
    let size = GridSize {
        columns: 80,
        rows: 6,
        cell_width: 8,
        cell_height: 16,
    };
    let mut term = Terminal::new(size, palette, 100_000);
    term.set_marker_nonce(NONCE);
    term.start_shell_blocks();
    let mut bytes = encode_marker(NONCE, MarkerKind::Ready, b"zsh");
    bytes.extend(encode_marker(NONCE, MarkerKind::State, b"/tmp"));
    bytes.extend(encode_marker(NONCE, MarkerKind::EditorReady, b""));
    bytes.extend(encode_marker(
        NONCE,
        MarkerKind::CommandStart,
        command.as_bytes(),
    ));
    term.feed(&bytes);
    term.feed(output.as_bytes());
    term.feed(&encode_marker(NONCE, MarkerKind::CommandEnd, b"0"));
    term.blocks().last().cloned().unwrap()
}

pub fn new_session(seed: u8) -> NewSession {
    NewSession {
        uid: uid(seed),
        title: format!("{MARKER} title {seed}"),
        layout: PaneTree::new().to_layout(),
        created_ms: 1_000,
        host: None,
    }
}

pub fn command(pane: u32, text: &str) -> CommandRecord {
    CommandRecord {
        pane: PaneKey(pane),
        kind: BlockKind::Command,
        text: text.to_string(),
        cwd: format!("/tmp/{MARKER}"),
        branch: Some(format!("{MARKER}-branch")),
        started_ms: 2_000,
        duration_ms: Some(5),
        exit: Some(0),
    }
}

pub fn fill(store: &mut SqliteStore, seed: u8, blocks: usize) {
    store.create(&new_session(seed)).unwrap();
    store
        .change(
            &uid(seed),
            &SessionChange::Pane(PaneRecord {
                key: PaneKey(1),
                cwd: format!("/tmp/{MARKER}"),
                shell: "zsh".to_string(),
                suggestions: true,
            }),
        )
        .unwrap();
    for index in 0..blocks {
        let text = format!("echo {MARKER} {index}");
        let bytes = encode_block(&block(&text, &format!("{MARKER} output {index}\r\n")));
        store
            .append(&uid(seed), &command(1, &text), &bytes)
            .unwrap();
    }
}
