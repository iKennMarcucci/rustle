use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::i18n::Text;
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_CONTROL, VK_ESCAPE, VK_SHIFT, VK_V};

use super::desktop::{Desktop, point_at, wait_for};
use super::front::{keyboard_is_ours, pointer_is_ours};
use super::hands::{drag, is_in_front, minimize, wheel, write};
use super::keyboard::{clipboard, stroke};
use super::live::{Session, label};
use super::resize::after_resize;
use crate::util::XResult;

const LIMIT: Duration = Duration::from_secs(30);
const REPLY: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_secs(1);
const WIDE: [i32; 4] = [10, 10, 820, 560];
const COLOURS: &str = "for i in 1 2 3 4 5 6; do printf \"\\e[3${i}mcolour $i \\e[4${i};30m on $i \\e[0m \"; done; echo; printf '\\e[38;2;255;120;0mtrue colour\\e[0m \\e[1mbold\\e[0m \\e[3mitalic\\e[0m \\e[4munderlined\\e[0m\\n'; ls --color=always /etc | head -20";
const GIT_BASH: &str = "git-bash";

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
    size(&session)?;
    vim(&session)?;
    less(&session)?;
    session.enter("clear")?;
    session.enter(COLOURS)?;
    thread::sleep(PAUSE);
    session.picture("colours")?;
    println!("panes: colours: see the picture");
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
    for (step, name) in ["size-1.txt", "size-2.txt"].into_iter().enumerate() {
        if step == 1 {
            session.window.place(WIDE)?;
        }
        let line = format!(
            "stty size > '{0}.part' && mv '{0}.part' '{0}'",
            in_bash(session, name)
        );
        let proof = session.app.root().join(name);
        let said = session.prove(&after_resize(&line), &proof, LIMIT)?;
        let pane = session
            .app
            .trace("frames.txt")
            .into_iter()
            .rev()
            .find_map(|(_, event)| event.strip_prefix("resize ").map(str::to_string))
            .and_then(|size| {
                let (columns, rows) = size.split_once('x')?;
                Some(format!("{rows} {columns}"))
            })
            .unwrap_or_default();
        println!("panes: the shell sees {said}, the pane has {pane} (rows, columns)");
        if said != pane {
            return Err("the shell and the pane have different sizes".to_string());
        }
    }
    Ok(())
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
    session.prove(&line, &proof, REPLY)?;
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
    session.prove(&line, &session.app.root().join(name), REPLY)?;
    thread::sleep(PAUSE);
    Ok(())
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
    let area = session.window.area()?;
    point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)?;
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
    let area = session.window.area()?;
    let middle = (area.top + area.bottom) / 2;
    let left = area.left + (area.right - area.left) * 45 / 100;
    drag((left, middle), (area.right - 60, middle))?;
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
    let pasted = session.prove(&rest, &proof, REPLY)?;
    println!("panes: pasted \"{pasted}\"");
    if pasted != copied {
        return Err("the pasted text is not what was copied".to_string());
    }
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
    let code = session.prove(&line, &proof, REPLY)?;
    println!("panes: Ctrl+C ended sleep with {code}");
    session.picture("interrupted")?;
    if code == "130" {
        Ok(())
    } else {
        Err("Ctrl+C did not interrupt".to_string())
    }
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
        let line = format!(
            "\"typed after resizing, step {step}\" | Tee-Object '{}'",
            proof.display()
        );
        session.prove(&line, &proof, LIMIT)?;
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
