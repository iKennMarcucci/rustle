use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use rustle_alias::{ScriptPolicy, policy_question};
use rustle_core::dirs::CONFIG_DIR;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_A, VK_CONTROL, VK_D, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB,
};

use super::desktop::{Desktop, click, point_at, strike, wait_for};
use super::hands::write;
use super::jobs::{Board, center};
use super::keyboard::stroke;
use super::live::label;
use super::runner::only_on_a_runner;
use crate::util::{XResult, io_context, run};

const REPLY: Duration = Duration::from_secs(10);
const FIRST_RUN: Duration = Duration::from_secs(45);
const MAC: &str = "aliases.sh";
const POWERSHELL_FILE: &str = r"state\aliases\aliases.ps1";
const MAC_TEXT: &str = "# Rustle aliases.\n\n# Short status\nalias gs='git status'\nexport KEEP=\"ñ\"\nalias ll='ls -la'\n";
const POLICY_VARIABLE: &str = "PSExecutionPolicyPreference";
const LEFT_PANE: i32 = 420;
const RIGHT_PANE: i32 = 860;
const PANE_MIDDLE: i32 = 380;
const MAIN_AREA: [i32; 4] = [10, 10, 1000, 700];
const LOW_AREA: [i32; 4] = [10, 10, 1000, 480];

struct Words {
    ready: &'static str,
    own: [(&'static str, &'static str); 2],
    also: &'static str,
    says: &'static str,
    pushed: &'static str,
    went: &'static str,
    undone: (&'static str, &'static str),
}

const POWERSHELL: Words = Words {
    ready: "'ready' | Set-Content '{}'",
    own: [("cd", "Write-Output went"), ("ls", "Write-Output listed")],
    also: "Git Bash",
    says: "@({line}) -join '|' | Set-Content '{proof}'",
    pushed: "pushed|a b|-x",
    went: "went|..",
    undone: (
        "('gp', 'cd', 'ls' | ForEach-Object { (Get-Alias $_).Definition })",
        "Get-ItemProperty|Set-Location|Get-ChildItem",
    ),
};

const BASH: Words = Words {
    ready: "echo ready > '{}'",
    own: [("cd", "echo went"), ("ls", "echo listed")],
    also: "PowerShell",
    says: "{line} > '{proof}'",
    pushed: "pushed a b -x",
    went: "went ..",
    undone: ("type -t gp cd ls", "builtin\nfile"),
};

struct Profile {
    shell: &'static str,
    id: &'static str,
    path: PathBuf,
    before: Vec<u8>,
}

/// Brings the aliases of a Mac, makes others in the form, uses, edits and removes them in open panes, and puts the line in copies of the profiles and out again.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `shell` - The id of the PowerShell to use, or `git-bash`.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(program: &Path, folder: &Path, shell: &str) -> XResult<()> {
    let words = match shell {
        "git-bash" => &BASH,
        _ => &POWERSHELL,
    };
    let desktop = Desktop::connect()?;
    let board = Board::open(
        program,
        shell,
        &desktop,
        folder,
        Language::En,
        Text::TabAlias,
    )?;
    let settings = board.file(CONFIG_DIR);
    let mac = settings.join(MAC);
    board.named(Text::SetUp)?;
    board.session.picture("aliases-empty")?;
    fs::write(&mac, MAC_TEXT).map_err(io_context("write the aliases of a Mac"))?;
    board.press(Text::TabAlias)?;
    board.shows("gs")?;
    board.shows("ll")?;
    board.session.picture("aliases-of-a-mac")?;
    println!("aliases: the two aliases of a Mac's aliases.sh came in");

    board.press(Text::TabSessions)?;
    let panes = [LEFT_PANE, RIGHT_PANE];
    pane(panes[0])?;
    stroke(&[VK_CONTROL, VK_SHIFT, VK_D])?;
    for (index, place) in panes.into_iter().enumerate() {
        pane(place)?;
        let opened = board.file(&format!("opened-{index}.txt"));
        let line = words.ready.replace("{}", &opened.display().to_string());
        board.session.prove(&line, &opened, FIRST_RUN)?;
    }

    board.press(Text::TabAlias)?;
    for (name, command) in words.own {
        board.press(Text::NewAlias)?;
        write(name)?;
        strike(&[VK_TAB])?;
        write(command)?;
        strike(&[VK_RETURN])?;
        board.shows(name)?;
    }
    board.press(Text::NewAlias)?;
    write("if")?;
    strike(&[VK_TAB])?;
    write("echo 'pushed")?;
    board.session.picture("aliases-problems")?;
    board
        .session
        .press(&format!("{}: {}", label(Text::AliasShells), words.also))?;
    board.fill(Text::AliasCommandPlaceholder, "echo 'pushed'")?;
    board.fill(Text::AliasNamePlaceholder, "gp")?;
    board.session.picture("aliases-form")?;
    board.press(Text::Save)?;
    board.shows("gp")?;
    board.session.picture("aliases-list")?;
    for (index, place) in panes.into_iter().enumerate() {
        let says = |name: &str, line: &str, wanted: &str| {
            board.says(words, place, &format!("{name}-{index}"), line, wanted)
        };
        says("first", "gp 'a b' -x", words.pushed)?;
        says("cd", "cd ..", words.went)?;
        says("ls", "ls", "listed")?;
    }
    println!("aliases: gp, cd and ls made in the form work in two panes of {shell} already open");
    board.session.picture("aliases-used")?;

    board.press(Text::TabAlias)?;
    board.open_row("gp")?;
    board.fill(Text::AliasCommandPlaceholder, "echo pulled")?;
    strike(&[VK_RETURN])?;
    board.shows("gp")?;
    for (index, place) in panes.into_iter().enumerate() {
        board.says(words, place, &format!("second-{index}"), "gp", "pulled")?;
    }
    println!("aliases: the edit reached both panes");

    profiles(&board, shell)?;

    for name in ["gp", "cd", "ls"] {
        board.press(Text::TabAlias)?;
        board.open_row(name)?;
        board.press(Text::Delete)?;
        board.confirm(Text::Delete)?;
        board.named(Text::NewAlias)?;
        wait_for(&format!("deleting {name}"), REPLY, || {
            board.find(name).ok()?.is_empty().then_some(())
        })?;
    }
    for (index, place) in panes.into_iter().enumerate() {
        let (asked, own) = words.undone;
        board.says(words, place, &format!("undone-{index}"), asked, own)?;
    }
    println!("aliases: once deleted, gp, cd and ls are the shell's own again in both panes");
    let after = fs::read(&mac).map_err(io_context("read the aliases of a Mac"))?;
    if after != MAC_TEXT.as_bytes() {
        return Err("the aliases.sh of a Mac changed".to_string());
    }
    println!("aliases: the aliases.sh of a Mac is byte for byte as it was");
    board.session.close()?;
    Ok(())
}

/// Puts the line in copies of the three startup files, loads them in the real shells and takes the line out.
///
/// # Arguments
/// * `board` - The window, with an alias `gp` that says `pulled`.
/// * `shell` - The id of the PowerShell in use, to name the pictures.
///
/// # Errors
/// Returns an error when a shell does not get the alias or a file does not get its bytes back.
fn profiles(board: &Board<'_>, shell: &str) -> XResult<()> {
    let files = copies(board)?;
    board.press(Text::SetUp)?;
    board.named(Text::RcTitle)?;
    let blocked: Vec<&str> = files
        .iter()
        .filter(|file| policy(file.id).is_some_and(|policy| policy != ScriptPolicy::Allowed))
        .map(|file| file.id)
        .collect();
    if !blocked.is_empty() {
        board.named(Text::CopyCommand)?;
    }
    println!("aliases: PowerShells of this PC that a policy keeps from their profile: {blocked:?}");
    board.session.picture("aliases-profiles")?;
    let changed: Vec<&Profile> = files
        .iter()
        .filter(|file| !blocked.contains(&file.id))
        .collect();
    let switch = || -> XResult<()> {
        for file in &changed {
            let start = format!("{} · ", file.shell);
            let found = board
                .session
                .matching(&start, |name| name.starts_with(&start))?;
            board.session.press(&found[0].name)?;
        }
        Ok(())
    };
    switch()?;
    board.session.picture("aliases-profiles-on")?;
    board.press(Text::Apply)?;
    for file in &changed {
        wait_for(
            &format!("adding the line for {}", file.shell),
            REPLY,
            || {
                let now = fs::read(&file.path).ok()?;
                (now.len() > file.before.len() && now.starts_with(&file.before)).then_some(())
            },
        )?;
        let said = outside(board, file)?;
        if !said.ends_with("pulled") {
            return Err(format!("{} said {said:?} outside Rustle", file.shell));
        }
    }
    println!(
        "aliases: the line in a copy of the profile brings gp to {} shells",
        changed.len()
    );
    board.press(Text::SetUp)?;
    board.named(Text::RcTitle)?;
    switch()?;
    board.press(Text::Apply)?;
    for file in &changed {
        wait_for(
            &format!("taking the line of {} out", file.shell),
            REPLY,
            || (fs::read(&file.path).ok()? == file.before).then_some(()),
        )?;
    }
    println!("aliases: without the line, every copy has its {shell} suite bytes back");
    Ok(())
}

/// Writes startup files for the shells of this PC in the folders of this run, each in another encoding.
///
/// # Arguments
/// * `board` - The window.
///
/// # Returns
/// The files of the shells that are installed.
///
/// # Errors
/// Returns an error when one cannot be written.
fn copies(board: &Board<'_>) -> XResult<Vec<Profile>> {
    let wide = "# perfil ñ €\r\n$own = 1"
        .encode_utf16()
        .flat_map(u16::to_le_bytes);
    let files = [
        Profile {
            shell: "PowerShell 7",
            id: "pwsh",
            path: board.file(r"Documents\PowerShell\Microsoft.PowerShell_profile.ps1"),
            before: [0xff, 0xfe].into_iter().chain(wide).collect(),
        },
        Profile {
            shell: "Windows PowerShell",
            id: "powershell",
            path: board.file(r"Documents\WindowsPowerShell\Microsoft.PowerShell_profile.ps1"),
            before: b"# perfil \xf1\r\n$own = 1\r\n".to_vec(),
        },
        Profile {
            shell: "Git Bash",
            id: "git-bash",
            path: board.file(".bashrc"),
            before: "# perfil ñ\nexport OWN=1".as_bytes().to_vec(),
        },
    ];
    let installed = shells();
    let mut found = Vec::new();
    for file in files {
        if !installed.iter().any(|shell| shell.id == file.id) {
            continue;
        }
        if let Some(folder) = file.path.parent() {
            fs::create_dir_all(folder).map_err(io_context("create a profile folder"))?;
        }
        fs::write(&file.path, &file.before).map_err(io_context("write a profile"))?;
        found.push(file);
    }
    Ok(found)
}

/// Asks a PowerShell of this PC for its execution policy, as Rustle does.
///
/// # Arguments
/// * `id` - The shell's id.
///
/// # Returns
/// The policy, or `None` for a shell that has none.
fn policy(id: &str) -> Option<ScriptPolicy> {
    let found = shells().into_iter().find(|shell| shell.id == id)?;
    let output = Command::new(found.program)
        .args(policy_question())
        .env_remove(POLICY_VARIABLE)
        .output()
        .ok()?;
    ScriptPolicy::parse(&String::from_utf8_lossy(&output.stdout))
}

/// Runs `gp` in a shell outside Rustle that reads one of the copies.
///
/// # Arguments
/// * `board` - The window.
/// * `file` - The copy.
///
/// # Returns
/// What the shell said.
///
/// # Errors
/// Returns an error when the shell does not start.
fn outside(board: &Board<'_>, file: &Profile) -> XResult<String> {
    let shell = shells()
        .into_iter()
        .find(|shell| shell.id == file.id)
        .ok_or("the shell is gone")?;
    let mut command = Command::new(shell.program);
    if file.id == "git-bash" {
        command
            .args(["--login", "-i", "-c", "gp"])
            .env("HOME", board.session.app.root());
    } else {
        let load = format!(". '{}'; gp", file.path.display());
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &load,
        ]);
    }
    let output = command.output().map_err(io_context("start a shell"))?;
    let said = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if said.is_empty() {
        println!("aliases: {}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(said)
}

/// Makes the first alias in Spanish, says no to the offer it brings and uses it in the open Command Prompt.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn spanish(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let board = Board::open(
        program,
        "cmd",
        &desktop,
        folder,
        Language::Es,
        Text::TabAlias,
    )?;
    let files = copies(&board)?;
    board.session.picture("es-aliases-empty")?;
    board.press(Text::NewAlias)?;
    board.session.picture("es-aliases-form-empty")?;
    write("gp")?;
    strike(&[VK_TAB])?;
    write("echo subido")?;
    let shells = text(Platform::Windows, Language::Es, Text::AliasShells);
    let cmd = text(Platform::Windows, Language::Es, Text::CommandPrompt);
    board.press_named(&format!("{shells}: {cmd}"))?;
    board.session.picture("es-aliases-no-shell")?;
    board.press_named(&format!("{shells}: {cmd}"))?;
    board.press_named(&format!("{shells}: PowerShell"))?;
    board.session.picture("es-aliases-form")?;
    board.press(Text::Save)?;
    board.named(Text::RcTitle)?;
    board.session.picture("es-aliases-offer")?;
    board.session.window.place(LOW_AREA)?;
    board.session.picture("es-aliases-offer-low")?;
    board.press(Text::NotNow)?;
    board.session.window.place(MAIN_AREA)?;
    board.shows("gp")?;
    board.session.picture("es-aliases-list")?;
    for file in &files {
        if fs::read(&file.path).map_err(io_context("read a profile"))? != file.before {
            return Err(format!("the file of {} changed without a yes", file.shell));
        }
    }
    println!("alias-pictures: the first alias offered the line and nothing changed without a yes");
    board.echoes("GP a", "subido a")?;
    board.open_row("gp")?;
    board.fill(Text::AliasCommandPlaceholder, "echo traido")?;
    strike(&[VK_RETURN])?;
    board.shows("gp")?;
    board.echoes("gp b", "traido b")?;
    board.session.picture("es-aliases-cmd")?;
    println!("alias-pictures: the open Command Prompt has the alias and its edit");
    held_back(&board)?;
    board.session.close_in(Language::Es)?;
    Ok(())
}

/// Edits an alias while another program holds the file of PowerShell, then lets go of it with its text broken.
///
/// # Arguments
/// * `board` - The window, with an alias `gp` for Command Prompt and PowerShell.
///
/// # Errors
/// Returns an error when the edit is lost, nobody says that PowerShell missed it, or a retry does not mend the file.
fn held_back(board: &Board<'_>) -> XResult<()> {
    let made = board.file(POWERSHELL_FILE);
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&made)
        .map_err(io_context("hold the aliases of PowerShell"))?;
    board.open_row("gp")?;
    board.fill(Text::AliasCommandPlaceholder, "echo otra")?;
    strike(&[VK_RETURN])?;
    board.named(Text::AliasesOutdated)?;
    board.shows("gp")?;
    board.session.picture("es-aliases-outdated")?;
    board.echoes("gp c", "otra c")?;
    drop(held);
    fs::write(&made, b"# \xf1").map_err(io_context("break the aliases of PowerShell"))?;
    board.press(Text::Retry)?;
    wait_for("mending the aliases of PowerShell", REPLY, || {
        fs::read_to_string(&made)
            .ok()
            .filter(|text| text.contains("@('gp', 'echo otra')"))
    })?;
    let notice = text(Platform::Windows, board.language, Text::AliasesOutdated);
    wait_for("taking the notice away", REPLY, || {
        board.find(notice).ok()?.is_empty().then_some(())
    })?;
    println!("alias-pictures: a file held by another program loses no alias and a retry mends it");
    Ok(())
}

/// Uses aliases while a policy stops the profile of Windows PowerShell, which Rustle must show and not change.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn blocked(program: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    set_policy("Restricted")?;
    let done = use_blocked(program, folder);
    set_policy("Undefined")?;
    done
}

/// Sets the policy of the user for Windows PowerShell.
///
/// # Arguments
/// * `policy` - The policy.
///
/// # Errors
/// Returns an error when PowerShell refuses.
fn set_policy(policy: &str) -> XResult<()> {
    let command = format!("Set-ExecutionPolicy -Scope CurrentUser {policy} -Force");
    run(Command::new("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &command,
        ])
        .env_remove("PSModulePath")
        .env_remove(POLICY_VARIABLE))
}

/// Does what `blocked` does once the policy is set.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
fn use_blocked(program: &Path, folder: &Path) -> XResult<()> {
    if policy("powershell") != Some(ScriptPolicy::Blocked) {
        return Err("the policy does not block, so this proves nothing".to_string());
    }
    let desktop = Desktop::connect()?;
    let board = Board::open(
        program,
        "powershell",
        &desktop,
        folder,
        Language::En,
        Text::TabAlias,
    )?;
    let files = copies(&board)?;
    board.press(Text::NewAlias)?;
    write("gp")?;
    strike(&[VK_TAB])?;
    write("Write-Output pushed")?;
    strike(&[VK_RETURN])?;
    board.named(Text::RcTitle)?;
    board.named(Text::CopyCommand)?;
    board.session.picture("aliases-policy")?;
    board.press(Text::Apply)?;
    let missing = |id: &str| files.iter().find(|file| file.id == id);
    let kept = missing("powershell").ok_or("Windows PowerShell is not installed")?;
    let other = missing("pwsh").ok_or("PowerShell 7 is not installed")?;
    wait_for("adding the line for PowerShell 7", REPLY, || {
        (fs::read(&other.path).ok()?.len() > other.before.len()).then_some(())
    })?;
    if fs::read(&kept.path).map_err(io_context("read a profile"))? != kept.before {
        return Err("the line went into a profile that a policy blocks".to_string());
    }
    if policy("powershell") != Some(ScriptPolicy::Blocked) {
        return Err("Rustle changed the policy".to_string());
    }
    board.says(&POWERSHELL, LEFT_PANE, "blocked", "gp now", "pushed|now")?;
    println!("blocked: the panel names the policy, nothing changed it and gp works in Rustle");
    board.session.close()?;
    Ok(())
}

/// Gives the keyboard to the pane under a point.
///
/// # Arguments
/// * `across` - How far from the left of the screen.
///
/// # Errors
/// Returns an error when Windows does not take the click.
fn pane(across: i32) -> XResult<()> {
    point_at(across, PANE_MIDDLE)?;
    click()
}

impl Board<'_> {
    /// Waits for the control with a text.
    ///
    /// # Arguments
    /// * `key` - The text.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    fn named(&self, key: Text) -> XResult<()> {
        let name = text(Platform::Windows, self.language, key);
        self.session.named(name).map(|_| ())
    }

    /// Waits for an alias in the list, whose row names its command too.
    ///
    /// # Arguments
    /// * `name` - The alias.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    fn shows(&self, name: &str) -> XResult<()> {
        self.session.named(name).map(|_| ())
    }

    /// Opens the form of an alias from its row.
    ///
    /// # Arguments
    /// * `name` - The alias.
    ///
    /// # Errors
    /// Returns an error when the form does not open.
    fn open_row(&self, name: &str) -> XResult<()> {
        self.press_named(name)?;
        self.named(Text::Save)
    }

    /// Clicks the button of the dialog in front, which has the same text as the one of the form below it.
    ///
    /// # Arguments
    /// * `key` - The text.
    ///
    /// # Errors
    /// Returns an error when the dialog does not open.
    fn confirm(&self, key: Text) -> XResult<()> {
        let name = text(Platform::Windows, self.language, key);
        let found = wait_for("asking first", REPLY, || {
            self.find(name).ok().filter(|found| found.len() > 1)
        })?;
        center(&found[0])?;
        click()
    }

    /// Replaces the text of a field of the form.
    ///
    /// # Arguments
    /// * `field` - The field's text.
    /// * `wanted` - What it must hold.
    ///
    /// # Errors
    /// Returns an error when the field does not appear.
    fn fill(&self, field: Text, wanted: &str) -> XResult<()> {
        self.press(field)?;
        strike(&[VK_CONTROL, VK_A])?;
        write(wanted)
    }

    /// Runs a command in a pane and checks its lines.
    ///
    /// # Arguments
    /// * `words` - How the shell writes a file.
    /// * `across` - Where the pane is.
    /// * `name` - What the command is about, which names its proof.
    /// * `line` - The command.
    /// * `wanted` - Its lines, joined.
    ///
    /// # Errors
    /// Returns an error when it says anything else.
    fn says(
        &self,
        words: &Words,
        across: i32,
        name: &str,
        line: &str,
        wanted: &str,
    ) -> XResult<()> {
        pane(across)?;
        let proof = self.file(&format!("{name}.txt"));
        let line = words
            .says
            .replace("{line}", line)
            .replace("{proof}", &proof.display().to_string());
        let said = self.session.prove(&line, &proof, FIRST_RUN)?;
        if said.replace("\r\n", "\n") == wanted {
            Ok(())
        } else {
            strike(&[VK_ESCAPE])?;
            Err(format!("`{line}` said {said:?}, not {wanted:?}"))
        }
    }

    /// Runs an alias in the open Command Prompt and checks what it prints.
    ///
    /// # Arguments
    /// * `line` - The command.
    /// * `wanted` - What it must print.
    ///
    /// # Errors
    /// Returns an error when it prints anything else.
    fn echoes(&self, line: &str, wanted: &str) -> XResult<()> {
        pane(LEFT_PANE)?;
        let proof = self.file(&format!("{wanted}.txt"));
        let line = format!("{line} > \"{}\"", proof.display());
        match self.session.prove(&line, &proof, FIRST_RUN)? {
            said if said == wanted => Ok(()),
            said => Err(format!("`{line}` said {said:?}, not {wanted:?}")),
        }
    }
}
