use std::fs;
use std::io::Write;
use std::path::Path;

use crate::util::{XResult, io_context};

pub type Row<'a> = (&'a str, Option<u64>, Option<u64>);

/// Prints a table of sizes, also in the summary of a CI run.
///
/// # Arguments
/// * `title` - The table's title.
/// * `rows` - Artifact name, measured size and optional limit, in bytes.
///
/// # Errors
/// Returns an error when the summary file exists but cannot be written.
pub fn show(title: &str, rows: &[Row<'_>]) -> XResult<()> {
    let table = render_table(rows);
    println!("{table}");
    write_step_summary(title, &table)
}

/// Renders the size rows as a Markdown table.
///
/// # Arguments
/// * `rows` - Artifact name, measured size and optional limit, in bytes.
///
/// # Returns
/// A Markdown table with sizes in megabytes.
fn render_table(rows: &[Row<'_>]) -> String {
    let mut table = String::from("| Artifact | Size (MB) | Limit (MB) |\n|---|---|---|\n");
    for (name, bytes, limit) in rows {
        let size = bytes.map_or("missing".to_string(), megabytes);
        let limit = limit.map_or("-".to_string(), megabytes);
        table.push_str(&format!("| {name} | {size} | {limit} |\n"));
    }
    table
}

/// Formats a byte count as decimal megabytes with two decimals.
///
/// # Arguments
/// * `bytes` - The byte count.
///
/// # Returns
/// The formatted value.
fn megabytes(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / 1_000_000.0)
}

/// Appends a section to the GitHub Actions step summary when running in CI.
///
/// # Arguments
/// * `title` - The section's title.
/// * `body` - Its Markdown.
///
/// # Errors
/// Returns an error when the summary file exists but cannot be written.
pub fn write_step_summary(title: &str, body: &str) -> XResult<()> {
    let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY") else {
        return Ok(());
    };
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .map_err(io_context("open step summary"))?;
    writeln!(file, "### {title}\n\n{body}").map_err(io_context("write step summary"))
}

/// Returns the total size in bytes of the regular files under a directory.
///
/// # Arguments
/// * `path` - Directory to measure; symbolic links are not followed.
///
/// # Errors
/// Returns an error when a directory entry cannot be read.
pub fn folder_bytes(path: &Path) -> XResult<u64> {
    let mut total = 0;
    for entry in fs::read_dir(path).map_err(io_context(format!("read {}", path.display())))? {
        let entry = entry.map_err(io_context("read entry"))?;
        let meta = entry.metadata().map_err(io_context("read metadata"))?;
        if meta.is_dir() {
            total += folder_bytes(&entry.path())?;
        } else if meta.is_file() {
            total += meta.len();
        }
    }
    Ok(total)
}
