use std::io::Result;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::order::name;
use crate::pane::{LIMIT, Pane, Start, fixture};
use crate::report::Report;
use crate::screen::Phase;
use crate::screens::{Ran, python_works, sample, spread};
use crate::shells::{self, Program};

const VI: &str = "Set-PSReadLineOption -EditMode Vi; ";
const NO_READLINE: &str = "Remove-Module PSReadLine; ";
const KEYS: [(&str, &[u8]); 2] = [
    ("Ctrl+Alt+Shift+F12 as CSI 24;8~", b"\x1b[24;8~"),
    (
        "Ctrl+Alt+Shift+F12 as a win32 key",
        b"\x1b[123;88;0;1;26;1_\x1b[123;88;0;0;26;1_",
    ),
];

struct Lab<'a> {
    host: Option<&'a Path>,
    program: Program,
    folder: PathBuf,
    exe: String,
}

impl Lab<'_> {
    /// Opens a pane that runs some PowerShell before the integration, as a profile does.
    ///
    /// # Arguments
    /// * `before` - The profile's text, ending in `; ` when not empty.
    ///
    /// # Returns
    /// The pane, at its first prompt.
    ///
    /// # Errors
    /// Returns the system error, or what was on screen without a prompt.
    fn open(&self, before: &str) -> Result<Pane> {
        self.open_with(before, &[])
    }

    /// Opens a pane with extra environment variables.
    ///
    /// # Arguments
    /// * `before` - The profile's text.
    /// * `env` - Names and values.
    ///
    /// # Returns
    /// The pane, at its first prompt.
    ///
    /// # Errors
    /// Returns the system error, or what was on screen without a prompt.
    fn open_with(&self, before: &str, env: &[(String, String)]) -> Result<Pane> {
        let mut start = Start::new(self.host, self.program, &self.folder);
        start.before = before;
        start.env = env;
        start.open()
    }
}

/// S3: checks submission, exit codes and start-up of one PowerShell.
///
/// # Arguments
/// * `host` - The bundled host's folder, or `None` for the inbox one.
/// * `program` - PowerShell 7 or 5.1.
/// * `count` - How many submissions each way.
///
/// # Returns
/// The process exit code.
///
/// # Errors
/// Returns the system error.
pub fn run(host: Option<&Path>, program: Program, count: usize) -> Result<i32> {
    let mut report = Report::new(&format!("S3 PowerShell, {program:?}, {}", name(host)));
    let lab = Lab {
        host,
        program,
        folder: fixture("powershell")?,
        exe: std::env::current_exe()?.display().to_string(),
    };
    versions(&report, &lab)?;
    for (label, before) in [("standard keys", ""), ("vi keys", VI)] {
        submissions(&mut report, &lab, label, before, &[], KEYS[0].1, count)?;
    }
    submissions(&mut report, &lab, KEYS[1].0, "", &[], KEYS[1].1, count / 5)?;
    submissions(
        &mut report,
        &lab,
        "PSReadLine unloaded",
        NO_READLINE,
        &[],
        KEYS[0].1,
        count / 5,
    )?;
    vi_command_mode(&mut report, &lab)?;
    texts(&mut report, &lab)?;
    exit_codes(&mut report, &lab)?;
    slow_profile(&mut report, &lab)?;
    keys_for_programs(&mut report, &lab)?;
    policies(&mut report, &lab)?;
    if program == Program::WindowsPowerShell {
        module_elsewhere(&mut report, &lab)?;
    }
    replaced_prompts(&mut report, &lab)?;
    python_environment(&mut report, &lab)?;
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        real_profile(&mut report, &lab)?;
    }
    surroundings(&mut report, &lab)?;
    access_denied(&mut report, &lab, "", "no transcript")?;
    let transcript = lab.folder.join("transcript.txt");
    let transcript = format!("Start-Transcript '{}' | Out-Null; ", transcript.display());
    access_denied(&mut report, &lab, &transcript, "with a transcript")?;
    job_object(&mut report, &lab)?;
    Ok(report.finish())
}

/// Records the versions in use.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn versions(report: &Report, lab: &Lab<'_>) -> Result<()> {
    let begun = Instant::now();
    let mut pane = lab.open("")?;
    let started = begun.elapsed();
    let blocks = pane.run(
        "\"$($PSVersionTable.PSVersion) PSReadLine $((Get-Module PSReadLine).Version) policy $(Get-ExecutionPolicy) mode $($ExecutionContext.SessionState.LanguageMode)\"",
    );
    report.note(
        "version",
        &format!(
            "{} first prompt {} ms",
            text_of(&blocks),
            started.as_millis()
        ),
    );
    Ok(())
}

/// Joins the lines of the blocks a command produced.
///
/// # Arguments
/// * `ran` - The blocks, or why there are none.
///
/// # Returns
/// The text.
fn text_of(ran: &Ran) -> String {
    match ran {
        Ok(blocks) => blocks
            .iter()
            .flat_map(|block| block.lines.iter())
            .cloned()
            .collect::<Vec<_>>()
            .join(" / "),
        Err(error) => error.clone(),
    }
}

/// Tells whether a command gave exactly one block with these lines and this code.
///
/// # Arguments
/// * `ran` - The blocks.
/// * `lines` - The lines.
/// * `exit` - The code.
///
/// # Returns
/// True when everything matches.
fn gave(ran: &Ran, lines: &[&str], exit: Option<i32>) -> bool {
    ran.as_ref().is_ok_and(
        |blocks| matches!(blocks.as_slice(), [block] if block.lines == lines && block.exit == exit),
    )
}

/// Submits many commands, each as soon as the prompt is ready.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
/// * `label` - What is special.
/// * `before` - The profile's text.
/// * `env` - Extra environment.
/// * `key` - The key that submits.
/// * `count` - How many.
///
/// # Errors
/// Returns the system error.
fn submissions(
    report: &mut Report,
    lab: &Lab<'_>,
    label: &str,
    before: &str,
    env: &[(String, String)],
    key: &[u8],
    count: usize,
) -> Result<()> {
    let mut pane = lab.open_with(before, env)?;
    pane.key = key.to_vec();
    let mut wrong = Vec::new();
    let mut times = Vec::new();
    let mut sent = 0;
    let first = history_entries(&mut pane);
    for number in 0..count {
        let text = format!("\"n{number}\"");
        let begun = Instant::now();
        let ran = pane.run_for(&text, Duration::from_secs(5));
        times.push(begun.elapsed());
        sent += 1;
        if !gave(&ran, &[&format!("n{number}")], Some(0)) {
            wrong.push(format!("{text}: {ran:?}"));
        }
        if ran.is_err() {
            break;
        }
    }
    let entries = history_entries(&mut pane) - first - 1;
    report.check(
        &format!("{count} submissions, {label}"),
        wrong.is_empty() && sent == count && usize::try_from(entries) == Ok(sent),
        &format!(
            "{sent} sent, {} wrong, {entries} history entries {}",
            wrong.len(),
            sample(&wrong)
        ),
    );
    report.note(
        &format!("submission to prompt, {label}"),
        &spread(&mut times),
    );
    Ok(())
}

/// Counts the entries of the session's history, the question included.
///
/// # Arguments
/// * `pane` - The pane.
///
/// # Returns
/// The count, 0 when PowerShell does not answer.
fn history_entries(pane: &mut Pane) -> i32 {
    text_of(&pane.run("(Get-History).Count"))
        .parse()
        .unwrap_or(0)
}

/// Submits while the line editor is in vi command mode.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn vi_command_mode(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let mut pane = lab.open(VI)?;
    let mut wrong = Vec::new();
    for round in 0..20 {
        pane.press(b"zz");
        pane.press(crate::shells::ESCAPE_KEY);
        pane.idle(Duration::from_millis(60));
        let ran = pane.run("'vi'");
        if !gave(&ran, &["vi"], Some(0)) {
            wrong.push(format!("round {round}: {ran:?}"));
        }
    }
    report.check(
        "submission from vi command mode, with text typed before",
        wrong.is_empty(),
        &format!("{} of 20 wrong {}", wrong.len(), sample(&wrong)),
    );
    Ok(())
}

/// Submits texts that typing would break: here-strings, many lines, long and non-Latin text.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn texts(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let mut pane = lab.open("")?;
    let first = history_entries(&mut pane);
    let long = "x".repeat(200_000);
    let cases: [(&str, String, Vec<&str>); 5] = [
        (
            "here-string",
            "@'\n first $x\n\n  \"second\"\n'@".to_string(),
            vec![" first $x", "", "  \"second\""],
        ),
        (
            "function over several lines",
            "function add($a, $b) {\n  $a + $b\n}\nadd 2 3".to_string(),
            vec!["5"],
        ),
        (
            "accents, CJK and emoji",
            "'ñ é 漢字 🙂'.Length; 'ñandú'".to_string(),
            vec!["9", "ñandú"],
        ),
        ("200 KB", format!("'{long}'.Length"), vec!["200000"]),
        (
            "leading blanks and a tab",
            "  'a\tb'".to_string(),
            vec!["a       b"],
        ),
    ];
    for (label, text, lines) in cases {
        let ran = pane.run(&text);
        let mut shown = text_of(&ran);
        shown.truncate(200);
        report.check(
            &format!("text: {label}"),
            gave(&ran, &lines, Some(0)),
            &shown,
        );
    }
    let entries = history_entries(&mut pane) - first - 1;
    let file = pane.run(
        "@([IO.File]::ReadAllLines((Get-PSReadLineOption).HistorySavePath) -like ('*ñan' + 'dú*')).Count",
    );
    report.check(
        "one history entry for each text, in the session and in the file",
        entries == 5 && text_of(&file) == "1",
        &format!(
            "{entries} entries for 5 texts, {} in the file",
            text_of(&file)
        ),
    );
    Ok(())
}

/// Compares exit codes with what each kind of failure must give.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn exit_codes(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let mut pane = lab.open("")?;
    let _ = pane.run("cmd /c exit 3");
    let errors = pane.run("$Error.Count");
    report.check(
        "the integration adds nothing to $Error",
        text_of(&errors) == "0",
        &text_of(&errors),
    );
    let cases = [
        ("cmd /c exit 0", 0),
        ("Get-Item nofile -ErrorAction Ignore", 1),
        ("cmd /c exit 3", 3),
        ("'after a failure'", 0),
        ("Get-Item nofile", 1),
        ("cmd /c exit 7; 'last one worked'", 0),
        ("cmd /c exit 7; Get-Item nofile", 1),
        ("Get-Item nofile; cmd /c exit 7", 1),
        ("throw 'x'", 1),
        ("1 +* 2", 1),
        ("if (", 1),
        ("'@", 1),
        ("nosuchcommand", 1),
        ("'a' | cmd /c exit 4", 4),
        ("cmd /c exit -1073741510", -1_073_741_510),
        ("Write-Error 'x'", 1),
        ("$x = 1", 0),
        ("1/0", 1),
        ("cmd /c exit 5", 5),
        ("Get-Item nofile -ErrorAction SilentlyContinue", 1),
        ("cmd /c exit 3", 3),
        ("Get-Item nofile -ErrorAction Ignore", 1),
        ("cmd /c exit 3", 3),
        ("cmd /c exit 3", 3),
        ("cmd /c exit 6 2>$null", 6),
        ("cmd /c 'echo x>&2& exit 6' 2>$null", 6),
        ("cmd /c 'echo x>&2& exit 6' 2>&1", 6),
        ("cmd /c 'echo x>&2& exit 0' 2>&1", 0),
        ("cmd /c 'echo x>&2& exit 0' 2>$null", 0),
        ("git -C $env:SystemRoot status 2>$null", 128),
        ("cmd /c 'echo x>&2& exit 6' 2>$null; Get-Item nofile", 1),
        ("$LASTEXITCODE", 0),
    ];
    let mut wrong = Vec::new();
    for (text, code) in cases {
        let ran = pane.run(text);
        let found = ran
            .as_ref()
            .ok()
            .and_then(|blocks| blocks.last())
            .and_then(|block| block.exit);
        if found != Some(code) {
            wrong.push(format!("{text}: {found:?} instead of {code}"));
        }
    }
    report.check(
        "exit codes",
        wrong.is_empty(),
        &format!(
            "{} of {} wrong {}",
            wrong.len(),
            cases.len(),
            sample(&wrong)
        ),
    );
    let message = pane.run(
        "$e = $null; [void][System.Management.Automation.Language.Parser]::ParseInput('if (', [ref]$null, [ref]$e); $e[0].Message",
    );
    let message = text_of(&message);
    let ran = pane.run("if (");
    let next = pane.run("'alive'");
    report.check(
        "an unfinished text fails at once with its error and nothing else",
        gave(&ran, &[&message], Some(1)) && gave(&next, &["alive"], Some(0)),
        &text_of(&ran),
    );
    let mut interrupted = Vec::new();
    for text in ["Start-Sleep 30", "ping -n 30 127.0.0.1"] {
        let before = pane.screen.blocks.len();
        pane.submit(text);
        pane.wait(LIMIT, |screen| screen.phase == Phase::Running);
        pane.idle(Duration::from_millis(500));
        let begun = Instant::now();
        pane.press(b"\x03");
        let ran = pane.finish(before, LIMIT);
        let code = ran
            .as_ref()
            .ok()
            .and_then(|blocks| blocks.last())
            .and_then(|block| block.exit);
        interrupted.push(format!(
            "{text}: code {code:?} after {} ms",
            begun.elapsed().as_millis()
        ));
    }
    let next = pane.run("'alive'");
    let stopped = interrupted.iter().all(|text| text.contains("-1073741510"));
    report.check(
        "Ctrl+C ends the command and the next one is whole",
        stopped && gave(&next, &["alive"], Some(0)),
        &interrupted.join(", "),
    );
    let mut after = Vec::new();
    for text in ["if (", "1 +* 2", "Get-Item nofile"] {
        let before = pane.screen.blocks.len();
        pane.submit("Start-Sleep 30");
        pane.wait(LIMIT, |screen| screen.phase == Phase::Running);
        pane.idle(Duration::from_millis(300));
        pane.press(b"\x03");
        let _ = pane.finish(before, LIMIT);
        let ran = pane.run(text);
        let code = ran.ok().and_then(|blocks| blocks.last()?.exit);
        after.push(format!("{text}: {code:?}"));
    }
    report.check(
        "a failure right after an interrupted command is a failure",
        after.iter().all(|text| text.ends_with("Some(1)")),
        &after.join(", "),
    );
    Ok(())
}

/// Starts with a profile that takes three seconds.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn slow_profile(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let begun = Instant::now();
    let mut pane = lab.open("Write-Host 'loading'; Start-Sleep 3; ")?;
    let waited = begun.elapsed();
    let startup = pane.screen.blocks.clone();
    let ran = pane.run("'first'");
    report.check(
        "a profile that takes 3 s",
        gave(&ran, &["first"], Some(0)) && startup.len() == 1 && startup[0].lines == ["loading"],
        &format!(
            "prompt after {} ms, start-up text {startup:?}, first command {}",
            waited.as_millis(),
            text_of(&ran)
        ),
    );
    Ok(())
}

/// Checks that the private key never reaches the program it starts.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn keys_for_programs(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let mut pane = lab.open("")?;
    let mut leaked = Vec::new();
    for _ in 0..20 {
        let ran = pane.run(&format!("& '{}' emit key 200 1", lab.exe));
        if text_of(&ran) != "no key" {
            leaked.push(text_of(&ran));
        }
    }
    report.check(
        "no key reaches a program that listens at once",
        leaked.is_empty(),
        &format!("{} of 20 runs saw a key {}", leaked.len(), sample(&leaked)),
    );
    let before = pane.screen.blocks.len();
    pane.submit("[Console]::ReadKey($true).KeyChar");
    pane.wait(LIMIT, |screen| screen.phase == Phase::Running);
    pane.idle(Duration::from_millis(300));
    let waiting = pane.screen.phase == Phase::Running;
    pane.press(b"k");
    let ran = pane.finish(before, LIMIT);
    report.check(
        "a program that asks for a key gets the user's",
        waiting && gave(&ran, &["k"], Some(0)),
        &text_of(&ran),
    );
    Ok(())
}

/// Starts under the execution policies of a default PC and of a strict company.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn policies(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    std::fs::write(lab.folder.join("unsigned.ps1"), "'ran'\r\n")?;
    for policy in ["Restricted", "AllSigned", "RemoteSigned"] {
        let env = [(
            "PSExecutionPolicyPreference".to_string(),
            policy.to_string(),
        )];
        let mut start = Start::new(lab.host, lab.program, &lab.folder);
        start.env = &env;
        match answer_publisher(start.launch()?) {
            Ok((mut pane, questions)) => {
                let ran = pane.run("\"PSReadLine $((Get-Module PSReadLine).Version)\"");
                let second = pane.run("cmd /c exit 6");
                let script = pane.run("& .\\unsigned.ps1");
                let in_force = if policy == "RemoteSigned" {
                    gave(&script, &["ran"], Some(0))
                } else {
                    script.as_ref().is_ok_and(|blocks| {
                        matches!(blocks.as_slice(), [block] if block.exit == Some(1) && !block.lines.is_empty() && !block.lines.contains(&"ran".to_string()))
                    })
                };
                report.check(
                    &format!("policy {policy}"),
                    in_force
                        && text_of(&ran).starts_with("PSReadLine")
                        && gave(&second, &[], Some(6)),
                    &format!(
                        "{}, {questions} questions before, an unsigned script gives: {}",
                        text_of(&ran),
                        text_of(&script)
                    ),
                );
            }
            Err(shown) => report.check(&format!("policy {policy}"), false, &shown),
        }
    }
    Ok(())
}

/// Starts 5.1 with a PSReadLine outside Program Files, as one installed for a user, under each policy.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn module_elsewhere(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let found =
        text_of(&lab.open("")?.run("(Get-Module PSReadLine).ModuleBase")).replace(" / ", "");
    let modules = lab.folder.join("modules");
    let copy = modules.join("PSReadLine");
    std::fs::create_dir_all(&copy)?;
    for file in std::fs::read_dir(&found)?.flatten() {
        if file.path().is_file() {
            std::fs::copy(file.path(), copy.join(file.file_name()))?;
        }
    }
    let system = std::env::var("SystemRoot").unwrap_or_default();
    let path = format!(
        "{};{system}\\System32\\WindowsPowerShell\\v1.0\\Modules",
        modules.display()
    );
    for policy in ["Restricted", "AllSigned", "RemoteSigned"] {
        let env = [
            (
                "PSExecutionPolicyPreference".to_string(),
                policy.to_string(),
            ),
            ("PSModulePath".to_string(), path.clone()),
        ];
        let mut pane = lab.open_with("", &env)?;
        let loaded = pane.run("\"[$((Get-Module PSReadLine).ModuleBase)]\"");
        let ran = pane.run("cmd /c exit 6");
        report.check(
            &format!("PSReadLine outside Program Files, policy {policy}"),
            gave(&ran, &[], Some(6)),
            &format!("loaded from {}", text_of(&loaded)),
        );
    }
    Ok(())
}

/// Answers "Run once" to PowerShell's own questions about a publisher until the prompt comes.
///
/// # Arguments
/// * `pane` - A pane that was just started.
///
/// # Returns
/// The pane at its first prompt, and how many questions it asked.
///
/// # Errors
/// Returns what was on screen without a prompt.
fn answer_publisher(mut pane: Pane) -> std::result::Result<(Pane, usize), String> {
    for questions in 0..10 {
        let asks = |screen: &crate::screen::Screen| {
            let row = screen.picture().cursor.1;
            screen.picture().rows[row].contains("[?]")
        };
        pane.wait(LIMIT, |screen| {
            screen.phase == Phase::Editing || asks(screen)
        });
        if pane.screen.phase == Phase::Editing {
            return Ok((pane, questions));
        }
        pane.press(b"r\r");
        pane.idle(Duration::from_millis(500));
    }
    Err(pane.screen.picture().rows.join(" / "))
}

/// Loads code that replaces the prompt, and counts the commands left without a status.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn replaced_prompts(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let profile = lab.folder.join("profile-text.txt");
    std::fs::write(
        &profile,
        "function prompt { 'mine> ' }\nfunction hello { 'hi' }\n",
    )?;
    let mut pane = lab.open("")?;
    let load = format!(
        ". ([scriptblock]::Create([IO.File]::ReadAllText('{}')))",
        profile.display()
    );
    let mut without = 0;
    let mut wrong = Vec::new();
    for text in [load.as_str(), "cmd /c exit 3", "hello", "cmd /c exit 4"] {
        let ran = pane.run(text);
        let wanted = text
            .strip_prefix("cmd /c exit ")
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        match ran.as_ref().map(Vec::as_slice) {
            Ok([block]) if block.exit.is_none() => without += 1,
            Ok([block]) if block.exit == Some(wanted) => {}
            _ => wrong.push(format!("{text}: {ran:?}")),
        }
    }
    report.check(
        "a profile that replaces the prompt is loaded again",
        without <= 1 && wrong.is_empty(),
        &format!(
            "{without} without status, {} wrong {}",
            wrong.len(),
            sample(&wrong)
        ),
    );
    let mut pane =
        lab.open("function prompt { [Console]::Write('noise'); cmd /c exit 9; 'mine> ' }; ")?;
    let first = pane.run("cmd /c exit 2");
    let second = pane.run("$LASTEXITCODE; $?");
    report.check(
        "a prompt that runs programs does not change the code",
        first.as_ref().is_ok_and(|blocks| {
            blocks
                .iter()
                .any(|block| block.exit == Some(2) && block.command.is_some())
        }) && text_of(&second).starts_with("2 / "),
        &format!("{} then {}", text_of(&first), text_of(&second)),
    );
    let mut pane = lab.open("Set-StrictMode -Version Latest; $ErrorActionPreference = 'Stop'; ")?;
    let ran = pane.run("cmd /c exit 2");
    let error = pane.run("Get-Item nofile");
    let next = pane.run("'fine'");
    report.check(
        "strict mode and Stop in the profile",
        gave(&ran, &[], Some(2)) && gave(&next, &["fine"], Some(0)),
        &format!(
            "error block {:?}",
            error.map(|blocks| blocks.last().and_then(|block| block.exit))
        ),
    );
    Ok(())
}

/// Turns a Python environment on and off, which wraps the prompt and puts it back.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn python_environment(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let made = python_works()
        && Command::new("python")
            .args(["-m", "venv", "--without-pip", "env"])
            .current_dir(&lab.folder)
            .status()
            .is_ok_and(|status| status.success());
    if !made {
        report.note("Python environment", "not run, Python is missing");
        return Ok(());
    }
    let env = [(
        "PSExecutionPolicyPreference".to_string(),
        "Bypass".to_string(),
    )];
    let mut pane = lab.open_with("", &env)?;
    let steps = [
        (". .\\env\\Scripts\\Activate.ps1", 0),
        ("cmd /c exit 3", 3),
        ("Get-Item nofile", 1),
        ("deactivate", 0),
        ("cmd /c exit 4", 4),
        (". .\\env\\Scripts\\Activate.ps1", 0),
        ("cmd /c exit 5", 5),
        ("deactivate", 0),
        (
            "$Error | ForEach-Object { \"$($_.CategoryInfo.Activity)\" }",
            0,
        ),
    ];
    let mut without = 0;
    let mut wrong = Vec::new();
    for (text, code) in steps {
        let ran = pane.run(text);
        match ran.as_ref().map(Vec::as_slice) {
            Ok([block]) if block.exit.is_none() => without += 1,
            Ok([block]) if block.exit == Some(code) => {}
            _ => wrong.push(format!("{text}: {ran:?}")),
        }
    }
    let shown: Vec<String> = pane
        .screen
        .blocks
        .iter()
        .map(|block| format!("{:?}", block.lines))
        .collect();
    report.check(
        "Python environment on and off, twice",
        without <= 2 && wrong.is_empty(),
        &format!(
            "{without} without status, {} wrong {}, lines {}",
            wrong.len(),
            sample(&wrong),
            shown.join(" ")
        ),
    );
    Ok(())
}

/// Starts with a real profile file; only on a machine that is thrown away afterwards.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn real_profile(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let path = PathBuf::from(text_of(&lab.open("")?.run("$PROFILE")).replace(" / ", ""));
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(
        &path,
        "function prompt { 'mine> ' }\nSet-PSReadLineOption -EditMode Emacs\n'from the profile'\n",
    )?;
    let mut start = Start::new(lab.host, lab.program, &lab.folder);
    start.profile = true;
    let env = [(
        "PSExecutionPolicyPreference".to_string(),
        "RemoteSigned".to_string(),
    )];
    start.env = &env;
    let opened = start.open();
    std::fs::remove_file(&path)?;
    let mut pane = opened?;
    let first = pane.screen.blocks.clone();
    let ran = pane.run("cmd /c exit 3");
    report.check(
        "a real profile file with its own prompt and Emacs keys",
        gave(&ran, &[], Some(3))
            && first
                .iter()
                .any(|block| block.lines == ["from the profile"]),
        &format!("{} gave {first:?}, then {ran:?}", path.display()),
    );
    Ok(())
}

/// Starts in surroundings that change how PowerShell writes or what it may do.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn surroundings(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let env = [("NO_COLOR".to_string(), "1".to_string())];
    submissions(report, lab, "NO_COLOR set", "", &env, KEYS[0].1, 20)?;
    let mut start = Start::new(lab.host, lab.program, &lab.folder);
    start.before = "$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'; ";
    let mut pane = start.launch()?;
    pane.idle(Duration::from_secs(4));
    let rows = pane.screen.picture().rows;
    let prompt = rows.iter().any(|row| row.starts_with("PS "));
    report.check(
        "Constrained Language Mode gives a plain prompt",
        prompt && pane.screen.markers.is_empty(),
        &format!(
            "{:?}",
            rows.iter()
                .filter(|row| !row.is_empty())
                .collect::<Vec<_>>()
        ),
    );
    Ok(())
}

/// Runs 200 native commands and looks for the error of report 21111.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
/// * `before` - The profile's text.
/// * `label` - What is special.
///
/// # Errors
/// Returns the system error.
fn access_denied(report: &mut Report, lab: &Lab<'_>, before: &str, label: &str) -> Result<()> {
    let mut pane = lab.open(before)?;
    let mut wrong = Vec::new();
    for number in 0..200 {
        let text = match number % 3 {
            0 => "git --version",
            1 => "cmd /c ver",
            _ => "cmd /c echo native",
        };
        let ran = pane.run(text);
        let clean = ran.as_ref().is_ok_and(|blocks| {
            matches!(blocks.as_slice(), [block] if block.exit == Some(0) && !block.lines.is_empty())
        });
        if !clean {
            wrong.push(format!("{text}: {ran:?}"));
        }
        if ran.is_err() {
            break;
        }
    }
    let errors = pane.run("$Error.Count; $Error | Select-Object -First 1 | Out-String");
    report.check(
        &format!("200 native commands without \"Access is denied\", {label}"),
        wrong.is_empty() && text_of(&errors).starts_with('0'),
        &format!(
            "{} wrong {}, $Error {}",
            wrong.len(),
            sample(&wrong),
            text_of(&errors)
        ),
    );
    Ok(())
}

/// Starts the shell with the console and a job object in one call.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn job_object(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let alias = Some(shells::store_alias())
        .filter(|alias| lab.program == Program::Pwsh && shells::present(alias));
    let paths = [
        ("the program", Some(lab.program.path())),
        ("the Store alias", alias),
    ];
    for (label, path) in paths {
        let what = format!("{label} starts with console and job object");
        let Some(path) = path else {
            report.note(&what, "not run, there is none");
            continue;
        };
        let mut start = Start::new(lab.host, lab.program, &lab.folder);
        start.path = Some(&path);
        start.job = true;
        let result = start.open().map(|mut pane| {
            let ran = pane.run("cmd /c exit 8");
            (pane.pty.in_job(), gave(&ran, &[], Some(8)))
        });
        report.check(
            &what,
            matches!(result, Ok((true, true))),
            &format!("{} (in the job, command right): {result:?}", path.display()),
        );
    }
    Ok(())
}
