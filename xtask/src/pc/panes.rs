use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::i18n::Text;
use rustle_core::metrics::size::SIDEBAR_DEFAULT;
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_CONTROL, VK_ESCAPE, VK_SHIFT, VK_V};

use super::blocks::prompt_after;
use super::desktop::{Desktop, point_at, wait_for};
use super::front::{keyboard_is_ours, pointer_is_ours};
use super::hands::{drag, is_in_front, minimize, scale, wheel, write};
use super::keyboard::{clipboard, stroke};
use super::live::{Session, label};
use crate::util::{XResult, io_context};

const LIMIT: Duration = Duration::from_secs(30);
const REPLY: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_secs(1);
const INTERRUPTED: &str = "130";
const WIDE: [i32; 4] = [10, 10, 820, 560];
const COLOURS: &str = "for i in 1 2 3 4 5 6; do printf \"\\e[3${i}mcolour $i \\e[4${i};30m on $i \\e[0m \"; done; echo; printf '\\e[38;2;255;120;0mtrue colour\\e[0m \\e[1mbold\\e[0m \\e[3mitalic\\e[0m \\e[4munderlined\\e[0m\\n'; ls --color=always /etc | tail -6";
const GIT_BASH: &str = "git-bash";
const INSIDE: f32 = 60.0;
const BLANK_ROWS: usize = 12;
const MOVED_TEXT: usize = 1_000;

/// Uses a Git Bash pane as people do: full-screen programs, resizes, scrolling, copying and interrupting.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work, or that Git Bash is not installed.
pub fn check(program: &Path, folder: &Path) -> XResult<()> {
    if !shells().iter().any(|shell| shell.id == GIT_BASH) {
        return Err("Git Bash is not installed".to_string());
    }
    let desktop = Desktop::connect()?;
    let session = Session::open(program, GIT_BASH, &desktop, folder)?;
    prompt_after(&session, 0, "the first prompt")?;
    size(&session)?;
    vim(&session)?;
    less(&session)?;
    session.enter("clear")?;
    session.enter(COLOURS)?;
    thread::sleep(PAUSE);
    session.picture("colours")?;
    println!("panes: colours: see the picture");
    blanks(&session)?;
    scroll(&session)?;
    copy(&session)?;
    interrupt(&session)?;
    second_copy(&session, program)?;
    grow(&session)?;
    let ended = session.close()?;
    println!("panes: closing the window ended {ended} programs");
    Ok(())
}

/// Names a file of the run the way Git Bash writes paths.
///
/// # Arguments
/// * `session` - The run.
/// * `name` - The file's name.
///
/// # Returns
/// The path with slashes.
fn in_bash(session: &Session<'_>, name: &str) -> String {
    session
        .app
        .root()
        .join(name)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Checks that the shell knows the size of the pane, before and after the window changes.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when the shell and the pane differ.
fn size(session: &Session<'_>) -> XResult<()> {
    let mut before = String::new();
    for (step, name) in ["size-1.txt", "size-2.txt"].into_iter().enumerate() {
        if step == 1 {
            session.window.place(WIDE)?;
        }
        let line = format!(
            "stty size > '{0}.part' && mv '{0}.part' '{0}'",
            in_bash(session, name)
        );
        let pane = wait_for("a new size of the pane", LIMIT, || {
            let size = pane_size(session).filter(|size| *size != before)?;
            thread::sleep(PAUSE);
            (pane_size(session)? == size).then_some(size)
        })?;
        session.prove(&line, &session.app.root().join(name), &pane, LIMIT)?;
        println!("panes: the shell sees {pane}, like the pane (rows, columns)");
        before = pane;
    }
    Ok(())
}

/// Reads the size the pane last gave its shell.
///
/// # Arguments
/// * `session` - The run.
///
/// # Returns
/// Rows and columns the way `stty size` prints them, or nothing before the first size.
fn pane_size(session: &Session<'_>) -> Option<String> {
    let events = session.app.trace("frames.txt");
    let mut sizes = events.iter().rev();
    let size = sizes.find_map(|(_, event)| event.strip_prefix("resize "))?;
    let (columns, rows) = size.split_once('x')?;
    Some(format!("{rows} {columns}"))
}

/// Writes a file with vim.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when the file is not there or holds something else.
fn vim(session: &Session<'_>) -> XResult<()> {
    let file = session.app.root().join("notes.txt");
    let opened = session.app.root().join("vim.txt");
    let asked = Instant::now();
    session.enter(&format!(
        "vim -c \"call writefile([], '{}')\" '{}'",
        in_bash(session, "vim.txt"),
        in_bash(session, "notes.txt")
    ))?;
    wait_for("opening vim", LIMIT, || opened.exists().then_some(()))?;
    println!("panes: vim opened after {} ms", asked.elapsed().as_millis());
    session.picture("vim-opened")?;
    write("iwritten in vim, ñ á €")?;
    session.picture("vim")?;
    stroke(&[VK_ESCAPE])?;
    session.enter(":wq")?;
    let text = wait_for("saving in vim", REPLY, || fs::read_to_string(&file).ok())?;
    println!("panes: vim wrote \"{}\"", text.trim_end());
    if text.trim_end() != "written in vim, ñ á €" {
        return Err("vim wrote something else".to_string());
    }
    session.picture("vim-left")?;
    Ok(())
}

/// Pages through text with less and leaves it.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when less does not leave.
fn less(session: &Session<'_>) -> XResult<()> {
    session.enter("seq -f 'line %g of a long text' 1 500 | less")?;
    thread::sleep(PAUSE * 2);
    write(" ")?;
    session.picture("less")?;
    write("q")?;
    let proof = session.app.root().join("less.txt");
    let line = format!("echo left > '{}'", in_bash(session, "less.txt"));
    session.prove(&line, &proof, "left", REPLY)?;
    println!("panes: less opened, paged and left");
    Ok(())
}

/// Fills the pane with the output of a command and waits until the prompt is back and nothing moves.
///
/// # Arguments
/// * `session` - The run.
/// * `line` - The command.
/// * `name` - The file that says it ended.
///
/// # Errors
/// Returns an error when the command does not end.
fn print(session: &Session<'_>, line: &str, name: &str) -> XResult<()> {
    let line = format!("clear; {line}; echo printed > '{}'", in_bash(session, name));
    session.prove(&line, &session.app.root().join(name), "printed", REPLY)?;
    thread::sleep(PAUSE);
    Ok(())
}

/// Finds where the pane can be used with the mouse, whatever the scale of the screen.
///
/// # Arguments
/// * `session` - The run, with the side bar as wide as in a new Rustle.
///
/// # Returns
/// A point near its left edge, one near its right edge and the middle of its height.
///
/// # Errors
/// Returns an error when the window is gone.
fn pane(session: &Session<'_>) -> XResult<[i32; 3]> {
    let area = session.window.area()?;
    let start = SIDEBAR_DEFAULT + INSIDE;
    let start = start as i32 * scale(session.window) as i32 / 100;
    Ok([
        area.left + start,
        area.right - INSIDE as i32,
        (area.top + area.bottom) / 2,
    ])
}

/// Checks that the narrow blanks Windows writes in its dates take a whole cell, as plain spaces do.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when the text after them moves.
fn blanks(session: &Session<'_>) -> XResult<()> {
    let row = "8:26 a. m. and the next column\n";
    let mut pictures = Vec::new();
    for (name, text) in [
        ("blanks-1", row.to_string()),
        (
            "blanks-2",
            row.replace(". m", ".\u{202f}m")
                .replace("6 a", "6\u{202f}a"),
        ),
    ] {
        let file = format!("{name}.txt");
        fs::write(session.app.root().join(&file), text.repeat(BLANK_ROWS))
            .map_err(io_context("write dates"))?;
        let line = format!("cat '{}'", in_bash(session, &file));
        print(session, &line, &format!("{name}-shown.txt"))?;
        pictures.push(session.picture(name)?);
    }
    let changed = differing(&pictures[0], &pictures[1]);
    println!("panes: narrow blanks instead of plain ones changed {changed} pixels");
    if changed < MOVED_TEXT {
        Ok(())
    } else {
        Err("the text after a narrow blank moved".to_string())
    }
}

/// Scrolls back with the wheel.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when the picture does not change, or does not come back.
fn scroll(session: &Session<'_>) -> XResult<()> {
    print(session, "seq -f 'row %g' 1 300", "rows.txt")?;
    let bottom = session.picture("scroll-bottom")?;
    let [left, right, middle] = pane(session)?;
    point_at((left + right) / 2, middle)?;
    wheel(20)?;
    let above = session.picture("scroll-up")?;
    wheel(-40)?;
    let back = session.picture("scroll-back")?;
    let changed = differing(&bottom, &above);
    let left = differing(&bottom, &back);
    println!("panes: the wheel changed {changed} pixels, {left} after coming back");
    if changed < 1_000 || left > changed / 10 {
        return Err("the wheel did not scroll".to_string());
    }
    Ok(())
}

/// Counts the pixels that differ between two pictures.
///
/// # Arguments
/// * `one` - A picture.
/// * `other` - Another of the same size.
///
/// # Returns
/// The count.
fn differing(one: &[u8], other: &[u8]) -> usize {
    let pixels = |picture: &[u8]| picture.as_chunks::<4>().0.to_vec();
    pixels(one)
        .iter()
        .zip(pixels(other))
        .filter(|(before, after)| before[..3] != after[..3])
        .count()
}

/// Selects text with the mouse, copies it with Ctrl+C and pastes it with Ctrl+Shift+V.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when the clipboard or the pane gets something else.
fn copy(session: &Session<'_>) -> XResult<()> {
    let row = "copied from a pane with the mouse ñ €";
    print(session, &format!("yes '{row}' | head -100"), "lines.txt")?;
    let [left, right, middle] = pane(session)?;
    drag((left, middle), (right, middle))?;
    session.picture("selected")?;
    stroke(&[VK_CONTROL, VK_C])?;
    thread::sleep(PAUSE);
    let copied = clipboard()?.trim().to_string();
    println!("panes: copied \"{copied}\"");
    if copied.is_empty() || !row.contains(&copied) {
        return Err("the copied text is not what was selected".to_string());
    }
    session.enter("clear")?;
    let proof = session.app.root().join("pasted.txt");
    write("echo '")?;
    stroke(&[VK_CONTROL, VK_SHIFT, VK_V])?;
    let rest = format!("' > '{}'", in_bash(session, "pasted.txt"));
    session.prove(&rest, &proof, &copied, REPLY)?;
    println!("panes: pasted what was copied");
    Ok(())
}

/// Interrupts a program that waits.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when the shell does not come back.
fn interrupt(session: &Session<'_>) -> XResult<()> {
    session.enter("clear; sleep 600")?;
    thread::sleep(PAUSE);
    stroke(&[VK_CONTROL, VK_C])?;
    let proof = session.app.root().join("interrupted.txt");
    let line = format!("echo $? > '{}'", in_bash(session, "interrupted.txt"));
    session.prove(&line, &proof, INTERRUPTED, REPLY)?;
    println!("panes: Ctrl+C ended sleep with {INTERRUPTED}");
    session.picture("interrupted")?;
    Ok(())
}

/// Types in PowerShell after its window grows and shrinks, when its line editor places the cursor by itself.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when a command does not run.
fn grow(session: &Session<'_>) -> XResult<()> {
    session.press(label(Text::NewSessionOptions))?;
    session.press("Windows PowerShell")?;
    session.enter("1..60")?;
    session.picture("grow-before")?;
    for (step, button) in [Text::MaximizeWindow, Text::RestoreWindow]
        .into_iter()
        .enumerate()
    {
        session.press(label(button))?;
        let proof = session.app.root().join(format!("grown-{step}.txt"));
        let text = format!("typed after resizing, step {step}");
        let line = format!("\"{text}\" | Tee-Object '{}'", proof.display());
        session.prove(&line, &proof, &text, LIMIT)?;
        write("unfinished line")?;
        session.picture(&format!("grow-{step}"))?;
        stroke(&[VK_CONTROL, VK_C])?;
    }
    println!("panes: PowerShell typed after the window grew and shrank, see the pictures");
    Ok(())
}

/// Starts Rustle again while its window is minimised and no key or click may be sent.
///
/// # Arguments
/// * `session` - The run.
/// * `program` - The program.
///
/// # Errors
/// Returns an error when they would be sent, the copy stays or the first window does not come forward.
fn second_copy(session: &Session<'_>, program: &Path) -> XResult<()> {
    minimize(session.window);
    if keyboard_is_ours().is_ok() || pointer_is_ours().is_ok() {
        return Err("keys and clicks would go on with the window minimised".to_string());
    }
    let code = session.app.start_again(program)?;
    wait_for("bringing the first window forward", REPLY, || {
        is_in_front(session.window).then_some(())
    })?;
    session.picture("second-start")?;
    println!("panes: a second start ended with {code} and the first window came forward");
    if code == 0 {
        Ok(())
    } else {
        Err("the second copy failed".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_colours_count_as_a_difference() {
        assert_eq!(
            differing(&[1, 2, 3, 0, 4, 5, 6, 0], &[1, 2, 3, 9, 4, 5, 7, 0]),
            1
        );
    }
}
