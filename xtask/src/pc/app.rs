use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use rustle_core::dirs::{CONFIG_DIR, DATA_ROOT_VARIABLE};
use rustle_core::i18n::Language;
use rustle_core::secret::KEYCHAIN_VARIABLE;

use crate::util::{XResult, io_context};

const SECRETS: &str = "rustle-suites";

pub struct App {
    pub child: Child,
    pub root: PathBuf,
}

impl App {
    /// Starts Rustle on empty folders of its own.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `language` - The language of its texts.
    ///
    /// # Returns
    /// The running program, stopped and cleaned up when dropped.
    ///
    /// # Errors
    /// Returns an error when the folders or the program fail.
    pub fn start(program: &Path, language: Language) -> XResult<Self> {
        let root = std::env::temp_dir().join(format!(
            "rustle-suite-{}-{}",
            std::process::id(),
            code(language)
        ));
        let settings = root.join(CONFIG_DIR);
        fs::create_dir_all(&settings).map_err(io_context("create the settings folder"))?;
        fs::write(
            settings.join("config.toml"),
            format!("[general]\nlanguage = \"{}\"\n", code(language)),
        )
        .map_err(io_context("write the settings"))?;
        let child = Command::new(program)
            .env(DATA_ROOT_VARIABLE, &root)
            .env(KEYCHAIN_VARIABLE, SECRETS)
            .spawn()
            .map_err(io_context("start Rustle"))?;
        Ok(Self { child, root })
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Names a language as the settings file does.
///
/// # Arguments
/// * `language` - The language.
///
/// # Returns
/// Its two letters.
pub fn code(language: Language) -> &'static str {
    match language {
        Language::En => "en",
        Language::Es => "es",
    }
}
