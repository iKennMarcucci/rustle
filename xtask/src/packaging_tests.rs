use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

use crate::util::workspace_root;

const LAST_PLACE: usize = 19;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("rustle-pack {tag} {}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn release(&self, without_windows: &str, args: &[&str]) -> Output {
        let settings = self.write(
            "release.toml",
            format!("without_windows = \"{without_windows}\"\n"),
        );
        Command::new(script("release.sh"))
            .args(args)
            .current_dir(&self.0)
            .env("RUSTLE_RELEASE_SETTINGS", settings)
            .output()
            .unwrap()
    }

    fn built(&self, version: &str) {
        let _ = fs::remove_dir_all(self.0.join("built"));
        let dmg = format!("Rustle-{version}-arm64.dmg");
        self.write(&format!("built/{dmg}"), "image");
        let sum = printed(
            Command::new("shasum")
                .args(["-a", "256", &dmg])
                .current_dir(self.0.join("built")),
        );
        self.write(&format!("built/{dmg}.sha256"), sum);
        for end in [".zip", ".zip.p7s", "-setup.exe", "-setup.exe.p7s"] {
            self.write(&format!("built/Rustle-{version}-windows-x64{end}"), end);
        }
        self.write("built/RELEASE_NOTES.md", "### Features\n");
        self.write("built/unexpected.txt", "x");
    }

    fn gather(&self, version: &str, without_windows: &str, releases: &Value) -> Output {
        self.write("releases.json", releases.to_string());
        let _ = fs::remove_dir_all(self.0.join("release"));
        self.release(
            without_windows,
            &["gather", version, "built", "releases.json", "release"],
        )
    }

    fn gathered(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.0.join("release/files"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn script(name: &str) -> PathBuf {
    workspace_root().join("packaging").join(name)
}

fn printed(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn hash(algorithm: &str, file: &Path) -> String {
    let line = printed(Command::new("shasum").args(["-a", algorithm]).arg(file));
    line.split_whitespace().next().unwrap().to_string()
}

fn releases(entries: &[(&str, bool)]) -> Value {
    entries
        .iter()
        .map(|(asset, prerelease)| {
            json!({"draft": false, "prerelease": prerelease, "assets": [{"name": asset}]})
        })
        .collect()
}

#[test]
fn the_certificate_file_is_the_pinned_one_everywhere() {
    let certificate = script("signing-certificate.der");
    let pin = fs::read_to_string(script("signing-certificate.sha1")).unwrap();
    assert_eq!(hash("1", &certificate), pin.trim());
    let install = fs::read_to_string(script("windows/install.ps1")).unwrap();
    assert!(install.contains(&format!("$pin = '{}'", hash("256", &certificate))));
    assert!(install.is_ascii());
}

#[test]
fn the_release_key_is_used_only_after_the_checks_of_the_tag() {
    let workflow =
        fs::read_to_string(workspace_root().join(".github/workflows/release.yml")).unwrap();
    let mut signers = Vec::new();
    for job in workflow.split("\n\n  ") {
        if !job.contains("secrets.") {
            continue;
        }
        let name = job.split(':').next().unwrap();
        let needs = job
            .lines()
            .find_map(|line| line.strip_prefix("    needs: "))
            .unwrap();
        let mut waits_for = needs.split(|letter: char| !letter.is_alphanumeric() && letter != '-');
        assert!(waits_for.any(|job| job == "build"), "{name}: {needs}");
        assert!(
            !job.contains("\n    if: "),
            "{name} has a condition of its own"
        );
        signers.push(name);
    }
    assert_eq!(signers, ["sign", "sign-windows"]);
}

#[test]
fn windows_is_left_out_of_one_hotfix_and_of_nothing_else() {
    let scratch = Scratch::new("hotfix");
    let answer = |without: &str, version: &str| {
        let output = scratch.release(without, &["has-windows", version]);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    assert_eq!(answer("", "0.6.1"), "true");
    assert_eq!(answer("0.6.1", "0.6.1"), "false");
    for version in ["0.6.0", "0.6.2", "0.6.1-rc.1", "0.6.10", "0.7.1"] {
        assert_eq!(answer("0.6.1", version), "true", "{version}");
    }
    for without in ["0.6.0", "0.6.1-rc.1", "v0.6.1", "0.6", "latest"] {
        let output = scratch.release(without, &["has-windows", "0.5.0"]);
        assert!(!output.status.success(), "{without}");
    }
    let shipped = printed(Command::new(script("release.sh")).args(["has-windows", "0.6.0"]));
    assert_eq!(shipped.trim(), "true");
}

#[test]
fn a_release_carries_exactly_the_files_of_its_kind() {
    let scratch = Scratch::new("files");
    let windows = |version: &str| {
        ["-setup.exe", "-setup.exe.p7s", ".zip", ".zip.p7s"]
            .map(|end| format!("Rustle-{version}-windows-x64{end}"))
            .to_vec()
    };
    let mac = |version: &str| {
        ["", ".sha256"]
            .map(|end| format!("Rustle-{version}-arm64.dmg{end}"))
            .to_vec()
    };
    for (version, without, expected) in [
        ("0.6.0-alpha.1", "", windows("0.6.0-alpha.1")),
        (
            "0.6.0-rc.1",
            "",
            [mac("0.6.0-rc.1"), windows("0.6.0-rc.1")].concat(),
        ),
        ("0.6.0", "0.6.1", [mac("0.6.0"), windows("0.6.0")].concat()),
        ("0.6.1", "0.6.1", mac("0.6.1")),
    ] {
        scratch.built(version);
        let output = scratch.gather(version, without, &json!([]));
        assert!(output.status.success(), "{version}: {output:?}");
        assert_eq!(scratch.gathered(), expected, "{version}");
        let sums = fs::read_to_string(scratch.0.join("release/SHA256SUMS")).unwrap();
        assert_eq!(sums.lines().count(), expected.len());
        assert!(scratch.0.join("release/RELEASE_NOTES.md").exists());
    }
}

#[test]
fn a_missing_empty_or_damaged_file_stops_the_release() {
    let scratch = Scratch::new("missing");
    let version = "0.6.0";
    let zip = format!("Rustle-{version}-windows-x64.zip");
    let refused = |change: &dyn Fn()| {
        scratch.built(version);
        change();
        let output = scratch.gather(version, "", &json!([]));
        assert!(!output.status.success(), "{output:?}");
    };
    let place = |name: &str| scratch.0.join("built").join(name);
    refused(&|| fs::remove_file(place(&zip)).unwrap());
    refused(&|| fs::write(place(&zip), "").unwrap());
    refused(&|| {
        fs::remove_file(place(&zip)).unwrap();
        std::os::unix::fs::symlink(place("unexpected.txt"), place(&zip)).unwrap();
    });
    refused(&|| fs::write(place(&format!("Rustle-{version}-arm64.dmg")), "other").unwrap());
    scratch.built("0.6.0");
    for version in ["../0.6.0", "0.6", "v0.6.0", "0.6.0 "] {
        let output = scratch.gather(version, "", &json!([]));
        assert!(!output.status.success(), "{version}");
    }
}

#[test]
fn a_pre_release_never_pushes_the_newest_stable_or_macos_release_out_of_the_feed() {
    let scratch = Scratch::new("feed");
    let feed = |stable: usize, image: usize| {
        let entries: Vec<(&str, bool)> = (0..30)
            .map(|place| {
                let asset = if place == image { "x.dmg" } else { "x.zip" };
                (asset, place != stable)
            })
            .collect();
        releases(&entries)
    };
    let accepted = |version: &str, feed: &Value| {
        scratch.built(version);
        scratch.gather(version, "", feed).status.success()
    };
    let last = LAST_PLACE - 1;
    assert!(accepted("0.6.0-alpha.9", &feed(last, last)));
    assert!(accepted("0.6.0-alpha.9", &feed(0, 0)));
    assert!(!accepted("0.6.0-alpha.9", &feed(LAST_PLACE, 0)));
    assert!(!accepted("0.6.0-rc.1", &feed(0, LAST_PLACE)));
    assert!(accepted("0.6.0", &feed(LAST_PLACE, LAST_PLACE)));
    let mut long = feed(0, 0);
    long[3]["body"] = Value::from("x".repeat(1_030_000));
    assert!(!accepted("0.6.0", &long));
    long[3]["body"] = Value::from("x".repeat(1_000_000));
    assert!(accepted("0.6.0", &long));
}

#[test]
fn files_are_signed_only_with_the_key_of_the_expected_certificate() {
    let scratch = Scratch::new("sign");
    for name in ["one", "two"] {
        printed(Command::new(script("throwaway-certificate.sh")).arg(scratch.0.join(name)));
    }
    let file = scratch.write("Rustle ñ.zip", [7; 5000]);
    let sign = |key: &str, certificate: &str| {
        let secret = |name: &str| fs::read_to_string(scratch.0.join(key).join(name)).unwrap();
        Command::new(script("windows/sign.sh"))
            .arg(scratch.0.join(certificate).join("certificate.der"))
            .arg(&file)
            .env("SIGNING_P12", secret("signing.p12.base64"))
            .env("SIGNING_PASSWORD", secret("password.txt"))
            .output()
            .unwrap()
    };
    let signature = scratch.0.join("Rustle ñ.zip.p7s");
    let refused = sign("one", "two");
    assert!(!refused.status.success() && !signature.exists());
    let signed = sign("one", "one");
    assert!(signed.status.success(), "{signed:?}");
    let size = fs::metadata(&signature).unwrap().len();
    assert!((1000..3000).contains(&size), "{size}");
    let said = format!("{signed:?}{refused:?}");
    for secret in ["password.txt", "signing.p12.base64"] {
        let secret = fs::read_to_string(scratch.0.join("one").join(secret)).unwrap();
        assert!(!said.contains(&secret));
    }
    let left = fs::read_dir(scratch.0.join("one")).unwrap().count();
    assert_eq!(left, 3, "the raw key is not kept");
}
