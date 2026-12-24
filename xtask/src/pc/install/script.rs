use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write, copy, sink};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rustle_core::opening::Opening;
use rustle_windows::{Launch, claim, sha256, signature_of};
use serde_json::{Value, json};

use super::product::Product;
use crate::conpty::system_tool;
use crate::pc::runner::only_on_a_runner;
use crate::util::{XResult, io_context};

const NEWEST: &str = "v9.1.0";
const PREVIEW: &str = "v9.2.0-alpha.1";
const FAILING: &str = "failing.exe";
const POWERSHELL_7: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
const PIN_START: &str = "$pin = '";
const LANGUAGE: &str = "$PSUICulture";
const PATIENCE: Duration = Duration::from_secs(5);

type Files = HashMap<String, Arc<Vec<u8>>>;

struct Case {
    name: &'static str,
    edit: Option<(&'static str, &'static str)>,
    releases: Option<Value>,
    downloads: Vec<(String, Arc<Vec<u8>>)>,
    setup: &'static str,
    open: bool,
    english: &'static str,
    spanish: &'static str,
}

struct Material {
    installer: Arc<Vec<u8>>,
    signature: Arc<Vec<u8>>,
    failing: Arc<Vec<u8>>,
    failing_signature: Arc<Vec<u8>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Piped,
    File,
}

/// Runs `install.ps1` in one PowerShell, piped and as a file, against a local list of releases that is right or wrong in every way it must notice.
///
/// # Arguments
/// * `setup` - The installer, with its signature beside it and `failing.exe`, a signed program that fails, too.
/// * `script` - `install.ps1`.
/// * `certificate` - The certificate the signatures were made with.
/// * `folder` - Where the scripts and logs go.
/// * `shell` - `powershell` or `pwsh`.
///
/// # Errors
/// Returns an error outside a CI runner, or naming the first answer that is not the expected one.
pub fn check(
    setup: &Path,
    script: &Path,
    certificate: &Path,
    folder: &Path,
    shell: &str,
) -> XResult<()> {
    only_on_a_runner()?;
    let shell = match shell {
        "powershell" => system_tool(r"WindowsPowerShell\v1.0\powershell.exe"),
        "pwsh" => PathBuf::from(POWERSHELL_7),
        _ => return Err(format!("{shell} is not powershell or pwsh")),
    };
    let product = Product::open(setup, folder, "en")?;
    if !product.details()?.is_empty() {
        return Err(format!("{} is already installed", product.name));
    }
    let read = |path: &Path| {
        fs::read(path)
            .map(Arc::new)
            .map_err(io_context(format!("read {}", path.display())))
    };
    let failing = setup.with_file_name(FAILING);
    let material = Material {
        installer: read(setup)?,
        signature: read(&signature_of(setup))?,
        failing: read(&failing)?,
        failing_signature: read(&signature_of(&failing))?,
    };
    let original = String::from_utf8(read(script)?.to_vec())
        .map_err(|error| format!("install.ps1 is not text: {error}"))?;
    let pin = sha256(&read(certificate)?).ok_or("no digest of the certificate")?;
    let trusting = with_pin(&original, &pin)?;
    if !original.contains(LANGUAGE) {
        return Err(format!("install.ps1 does not look at {LANGUAGE}"));
    }
    let cases = cases(&material);
    let mut files = Files::new();
    for case in &cases {
        let mut text = if case.name == "real-certificate" {
            original.clone()
        } else {
            trusting.clone()
        };
        if let Some((from, to)) = case.edit {
            if !text.contains(from) {
                return Err(format!("install.ps1 has no {from}"));
            }
            text = text.replace(from, to);
        }
        let place = folder.join(format!("{}.ps1", case.name));
        fs::write(&place, text.replace(LANGUAGE, "'es-ES'"))
            .map_err(io_context("write a script"))?;
        files.insert(format!("/{}/install.ps1", case.name), Arc::new(text.into()));
        if let Some(releases) = &case.releases {
            files.insert(
                format!("/{}/releases.json", case.name),
                Arc::new(releases.to_string().into()),
            );
        }
        for (name, content) in &case.downloads {
            files.insert(format!("/{}/{name}", case.name), Arc::clone(content));
        }
    }
    let address = serve(files)?;
    let mut runs = 0;
    for case in &cases {
        for (way, spanish) in [(Way::Piped, false), (Way::File, true)] {
            run(&shell, case, way, spanish, &address, folder, &product)?;
            runs += 1;
        }
    }
    plain_file(&shell, &folder.join("wrong-digest.ps1"), &address)?;
    println!(
        "install script: {} situations, {runs} runs of {}, piped in English and as a file in Spanish",
        cases.len(),
        shell.display()
    );
    Ok(())
}

/// Changes the certificate the script trusts.
///
/// # Arguments
/// * `script` - The script.
/// * `pin` - The SHA-256 of the other certificate.
///
/// # Returns
/// The changed script.
///
/// # Errors
/// Returns an error when the script names no certificate.
fn with_pin(script: &str, pin: &str) -> XResult<String> {
    let start = script
        .find(PIN_START)
        .ok_or("install.ps1 names no certificate")?
        + PIN_START.len();
    let end = start + script[start..].find('\'').ok_or("the pin has no end")?;
    Ok(format!("{}{pin}{}", &script[..start], &script[end..]))
}

/// Describes one release as GitHub's list does.
///
/// # Arguments
/// * `tag` - The tag.
/// * `assets` - Its files with their digests.
///
/// # Returns
/// The entry.
fn release(tag: &str, assets: &[(String, Option<String>)]) -> Value {
    let assets: Vec<Value> = assets
        .iter()
        .map(|(name, digest)| json!({"name": name, "digest": digest}))
        .collect();
    json!({"tag_name": tag, "draft": false, "prerelease": tag.contains('-'), "assets": assets})
}

/// Describes a release that holds the Windows installer.
///
/// # Arguments
/// * `tag` - The tag.
/// * `digest` - The digest the list gives for the installer.
///
/// # Returns
/// The entry.
fn windows_release(tag: &str, digest: Option<String>) -> Value {
    let name = installer_name(tag);
    let signature = format!("{name}.p7s");
    release(tag, &[(name, digest), (signature, None)])
}

/// Names the installer of a release.
///
/// # Arguments
/// * `tag` - The tag.
///
/// # Returns
/// The file name.
fn installer_name(tag: &str) -> String {
    format!(
        "Rustle-{}-windows-x64-setup.exe",
        tag.trim_start_matches('v')
    )
}

/// Lists the situations the script must tell apart.
///
/// # Arguments
/// * `material` - The installer and the program that fails, with their signatures.
///
/// # Returns
/// The situations.
fn cases(material: &Material) -> Vec<Case> {
    let digest = |bytes: &[u8]| sha256(bytes).map(|hash| format!("sha256:{hash}"));
    let right = digest(&material.installer);
    let mac_only = || release("v9.9.9", &[("Rustle-9.9.9-arm64.dmg".to_string(), None)]);
    let files = |tag: &str, content: &Arc<Vec<u8>>, signature: &Arc<Vec<u8>>| {
        let name = installer_name(tag);
        vec![
            (format!("{tag}/{name}"), Arc::clone(content)),
            (format!("{tag}/{name}.p7s"), Arc::clone(signature)),
        ]
    };
    let good = || files(NEWEST, &material.installer, &material.signature);
    let one = |tag: &str| json!([mac_only(), windows_release(tag, right.clone())]);
    let base = |name, english, spanish| Case {
        name,
        edit: None,
        releases: Some(one(NEWEST)),
        downloads: good(),
        setup: "",
        open: false,
        english,
        spanish,
    };
    let garbage = Arc::new(b"not the newest one".to_vec());
    vec![
        Case {
            releases: Some(json!([
                mac_only(),
                windows_release(PREVIEW, None),
                windows_release("v9.0.0", None),
                windows_release(NEWEST, right.clone()),
                windows_release("v8.10.0", None),
            ])),
            downloads: [good(), files("v9.0.0", &garbage, &garbage)].concat(),
            ..base("newest", "v9.1.0 is installed", "v9.1.0 está instalado")
        },
        Case {
            releases: Some(json!([windows_release(PREVIEW, right.clone())])),
            downloads: files(PREVIEW, &material.installer, &material.signature),
            setup: "$env:RUSTLE_VERSION = '9.2.0-alpha.1'",
            ..base("chosen", "alpha.1 is installed", "alpha.1 está instalado")
        },
        Case {
            releases: Some(json!([windows_release(NEWEST, digest(b"other"))])),
            ..base(
                "wrong-digest",
                "its checksum does not match",
                "su checksum no coincide",
            )
        },
        Case {
            downloads: files(NEWEST, &material.installer, &material.failing_signature),
            ..base(
                "wrong-signature",
                "not signed with the certificate",
                "no está firmada con el certificado",
            )
        },
        base(
            "real-certificate",
            "not signed with the certificate",
            "no está firmada con el certificado",
        ),
        Case {
            edit: Some(("$architecture = 'AMD64'", "$architecture = 'ARM64'")),
            ..base(
                "other-processor",
                "needs a PC with an x64 processor",
                "necesita un PC con procesador x64",
            )
        },
        Case {
            edit: Some(("$build = 26100", "$build = 99999")),
            ..base(
                "old-windows",
                "needs Windows 11 version 24H2",
                "necesita Windows 11 versión 24H2",
            )
        },
        Case {
            open: true,
            releases: None,
            ..base(
                "rustle-open",
                "Rustle is open. Close it",
                "Rustle está abierto. Ciérralo",
            )
        },
        Case {
            releases: Some(json!([mac_only()])),
            ..base("no-windows", "None of the published", "Ninguna de las")
        },
        Case {
            releases: Some(json!([])),
            ..base("no-releases", "None of the published", "Ninguna de las")
        },
        Case {
            releases: Some(one(PREVIEW)),
            ..base(
                "only-preview",
                "$env:RUSTLE_VERSION = 'v9.2.0-alpha.1'",
                "no hay una versión estable",
            )
        },
        Case {
            setup: "$env:RUSTLE_VERSION = 'v1.2.3'",
            ..base(
                "unknown-version",
                "There is no Rustle v1.2.3 for Windows",
                "No hay Rustle v1.2.3 para Windows",
            )
        },
        Case {
            downloads: Vec::new(),
            ..base(
                "no-download",
                "Could not download Rustle",
                "No se pudo descargar Rustle",
            )
        },
        Case {
            releases: None,
            ..base(
                "no-list",
                "Could not read the list of releases",
                "No se pudo leer la lista de versiones",
            )
        },
        Case {
            setup: "$env:RUSTLE_UPDATE_FEED = 'http://example.com/releases.json'",
            ..base(
                "plain-http",
                "must be an https address",
                "debe ser una dirección https",
            )
        },
        Case {
            releases: Some(json!([windows_release(NEWEST, digest(&material.failing))])),
            downloads: files(NEWEST, &material.failing, &material.failing_signature),
            ..base(
                "failing-installer",
                "The installer stopped with code",
                "El instalador terminó con el código",
            )
        },
        Case {
            setup: "$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'",
            ..base(
                "limited-powershell",
                "limits what PowerShell may do",
                "limita lo que puede hacer PowerShell",
            )
        },
    ]
}

/// Runs the script in one situation and checks its answer, the session it ran in and what it left.
///
/// # Arguments
/// * `shell` - The PowerShell.
/// * `case` - The situation.
/// * `way` - How the script is started.
/// * `spanish` - Whether the user's language is Spanish.
/// * `address` - The local server.
/// * `folder` - Where the scripts are.
/// * `product` - What the installer installs.
///
/// # Errors
/// Returns an error when anything is not as expected.
fn run(
    shell: &Path,
    case: &Case,
    way: Way,
    spanish: bool,
    address: &str,
    folder: &Path,
    product: &Product,
) -> XResult<()> {
    let (culture, expected) = if spanish {
        ("es-ES", case.spanish)
    } else {
        ("en-US", case.english)
    };
    let script = folder.join(format!("{}.ps1", case.name));
    let start = match way {
        Way::Piped => format!(
            "Invoke-RestMethod '{address}/{}/install.ps1' | Invoke-Expression",
            case.name
        ),
        Way::File => format!("& '{}'", script.display()),
    };
    let session = format!(
        "\u{feff}[Console]::OutputEncoding = [Text.Encoding]::UTF8\n\
         $env:RUSTLE_UPDATE_FEED = '{address}/{}/releases.json'\n\
         Import-Module Microsoft.PowerShell.Management, Microsoft.PowerShell.Utility\n\
         {}\n\
         $before = $null; $names = $null; $problem = $null\n\
         $before = (Get-ChildItem function:, variable:, alias:).Name\n\
         try {{ {start} }} catch {{ $problem = $_.Exception.Message }}\n\
         $names = (Get-ChildItem function:, variable:, alias:).Name\n\
         \"answer: $problem\"\n\
         \"left: $(($names | Where-Object {{ $before -notcontains $_ }}) -join ' ')\"\n\
         \"preferences: $ErrorActionPreference $ProgressPreference\"\n",
        case.name, case.setup
    );
    let file = folder.join("session.ps1");
    fs::write(&file, session).map_err(io_context("write the session"))?;
    let rustle = case
        .open
        .then(|| {
            claim(&folder.join("open"), &Opening::Nothing, |_, _| {})
                .map_err(io_context("stand in for Rustle"))
        })
        .transpose()?;
    if rustle
        .as_ref()
        .is_some_and(|launch| !matches!(launch, Launch::First(_)))
    {
        return Err("another Rustle is open".to_string());
    }
    let output = Command::new(shell)
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(&file)
        .output()
        .map_err(io_context(format!("start {}", shell.display())))?;
    drop(rustle);
    let said = String::from_utf8_lossy(&output.stdout).replace('\r', "");
    let complain = |problem: &str| {
        let errors = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{} in {} ({culture}): {problem}\n{said}\n{errors}",
            case.name,
            shell.display()
        ))
    };
    if !said.contains(expected) {
        return complain(&format!("it did not say \"{expected}\""));
    }
    if !said.contains("preferences: Continue Continue") {
        return complain("it changed the preferences of the session");
    }
    let left = said
        .lines()
        .find_map(|line| line.strip_prefix("left: "))
        .unwrap_or("?");
    if left
        .split_whitespace()
        .any(|name| !["Matches", "StackTrace", "PSItem", "_", "Error"].contains(&name))
    {
        return complain(&format!("it left {left} in the session"));
    }
    let installed = !product.details()?.is_empty();
    let succeeded = expected.contains("is installed") || expected.contains("está instalado");
    if installed != succeeded {
        return complain("the program is not as it should be");
    }
    if installed {
        let code = product.uninstall()?;
        if code != 0 {
            return complain(&format!("the uninstaller ended with {code}"));
        }
    }
    let leftovers = fs::read_dir(std::env::temp_dir())
        .map_err(io_context("read the temporary folder"))?
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("rustle-install-")
        })
        .count();
    if leftovers > 0 {
        return complain("it left its temporary folder");
    }
    Ok(())
}

/// Runs a refused script with `-File` alone and checks the exit code other programs see.
///
/// # Arguments
/// * `shell` - The PowerShell.
/// * `script` - A script that refuses.
/// * `address` - The local server.
///
/// # Errors
/// Returns an error when the exit code says that it worked.
fn plain_file(shell: &Path, script: &Path, address: &str) -> XResult<()> {
    let output = Command::new(shell)
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(script)
        .env(
            "RUSTLE_UPDATE_FEED",
            format!("{address}/wrong-digest/releases.json"),
        )
        .output()
        .map_err(io_context(format!("start {}", shell.display())))?;
    if output.status.code() == Some(1) {
        Ok(())
    } else {
        Err(format!(
            "a refusal with -File ended with {:?}",
            output.status.code()
        ))
    }
}

/// Serves some files on this computer until the suite ends.
///
/// # Arguments
/// * `files` - Contents by path.
///
/// # Returns
/// The server's address.
///
/// # Errors
/// Returns an error when no port is free.
fn serve(files: Files) -> XResult<String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(io_context("open a port"))?;
    let address = listener
        .local_addr()
        .map_err(io_context("read the port"))?
        .to_string();
    thread::spawn(move || {
        for connection in listener.incoming().flatten() {
            let _ = answer(connection, &files);
        }
    });
    Ok(format!("http://{address}"))
}

/// Answers one request and waits until the client has read it all and closed.
///
/// # Arguments
/// * `connection` - The connection.
/// * `files` - Contents by path.
///
/// # Errors
/// Returns the I/O error.
fn answer(connection: TcpStream, files: &Files) -> std::io::Result<()> {
    connection.set_read_timeout(Some(PATIENCE))?;
    let mut stream = &connection;
    let mut lines = BufReader::new(stream).lines();
    let request = lines.next().transpose()?.unwrap_or_default();
    while lines
        .next()
        .transpose()?
        .is_some_and(|line| !line.is_empty())
    {}
    let path = request.split(' ').nth(1).unwrap_or_default();
    let (status, body) = match files.get(path) {
        Some(body) => ("200 OK", body.as_slice()),
        None => ("404 Not Found", b"".as_slice()),
    };
    let kind = if path.ends_with(".json") {
        "application/json"
    } else {
        "text/plain; charset=utf-8"
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    connection.shutdown(Shutdown::Write)?;
    copy(&mut stream, &mut sink()).map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn the_local_server_gives_its_files_and_nothing_else() {
        let files = Files::from([("/a/b.json".to_string(), Arc::new(b"[]".to_vec()))]);
        let address = serve(files).unwrap();
        let ask = |path: &str| {
            let mut connection = TcpStream::connect(address.trim_start_matches("http://")).unwrap();
            write!(connection, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut said = String::new();
            connection.read_to_string(&mut said).unwrap();
            said
        };
        for _ in 0..200 {
            let found = ask("/a/b.json");
            assert!(found.starts_with("HTTP/1.1 200") && found.ends_with("\r\n\r\n[]"));
            assert!(ask("/a/c.json").starts_with("HTTP/1.1 404"));
        }
    }

    #[test]
    fn the_trusted_certificate_can_be_replaced_for_a_test() {
        let script = with_pin("a\n$pin = 'old'\n$b = 'c'", "new").unwrap();
        assert_eq!(script, "a\n$pin = 'new'\n$b = 'c'");
        assert!(with_pin("nothing", "new").is_err());
    }
}
