#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use rustle_jobs::{
    Binding, MASK, MAX_VALUE_BYTES, Missing, Policy, ResolveError, ResolvedStep, StepShell,
    ValueProblem, mask_secrets, placeholders, render_command, render_value, resolve, secret_env,
    single_quoted_placeholders, value_problem,
};
use support::{env, job, secret, values};

fn bind(name: &str, value: &str, secret: bool) -> Binding {
    Binding {
        name: name.to_string(),
        value: value.to_string(),
        secret,
    }
}

#[test]
fn only_exact_placeholders_are_variables() {
    assert_eq!(
        placeholders("deploy {{env}} {{tag}} {{env}}", None),
        vec!["env", "tag", "env"]
    );
    for literal in [
        "{{ name }}",
        "{{.State.Status}}",
        "${{ github.sha }}",
        "{{a-b}}",
        "{{1a}}",
        "{{}}",
        "{{name}",
        "{name}}",
        "{{name }}",
        "plain text",
    ] {
        assert!(placeholders(literal, None).is_empty(), "{literal}");
    }
    assert_eq!(placeholders("{{{x}}}", None), vec!["x"]);
    assert_eq!(placeholders("a{{b}}c{{d}}", None), vec!["b", "d"]);
    assert_eq!(
        placeholders(&format!("{{{{{}}}}}", "a".repeat(65)), None),
        Vec::<&str>::new()
    );
}

#[test]
fn a_backslash_keeps_a_placeholder_literal() {
    assert!(placeholders(r"echo \{{name}}", None).is_empty());
    let bindings = [bind("name", "value", false)];
    assert_eq!(
        render_command(r"echo \{{name}} {{name}}", &bindings, None).unwrap(),
        "echo {{name}} value"
    );
    assert_eq!(
        render_command(r"a\b {{name}}", &bindings, None).unwrap(),
        r"a\b value"
    );
}

#[test]
fn values_go_in_as_text_and_secrets_as_an_environment_reference() {
    let bindings = [
        bind("flags", "-v --dry-run", false),
        bind("token", "s3cr3t!", true),
    ];
    assert_eq!(
        render_command("tool {{flags}} --token \"{{token}}\"", &bindings, None).unwrap(),
        "tool -v --dry-run --token \"${RUSTLE_SECRET_token}\""
    );
    assert_eq!(
        render_value("Bearer {{token}}", &bindings, None).unwrap(),
        "Bearer s3cr3t!"
    );
    assert_eq!(secret_env("token"), "RUSTLE_SECRET_token");
    assert_eq!(
        render_command("no placeholders", &[], None).unwrap(),
        "no placeholders"
    );
}

#[test]
fn an_empty_or_missing_value_is_never_substituted() {
    let bindings = [bind("dir", "", false)];
    assert_eq!(
        render_command("rm -rf {{dir}}/", &bindings, None),
        Err(Missing("dir".to_string()))
    );
    assert_eq!(
        render_value("{{other}}", &bindings, None),
        Err(Missing("other".to_string()))
    );
}

#[test]
fn values_are_one_line_up_to_the_limit() {
    assert_eq!(value_problem(""), Some(ValueProblem::Empty));
    assert_eq!(value_problem("a\nb"), Some(ValueProblem::Multiline));
    assert_eq!(value_problem("a\0b"), Some(ValueProblem::Multiline));
    assert_eq!(value_problem(&"x".repeat(MAX_VALUE_BYTES)), None);
    assert_eq!(
        value_problem(&"x".repeat(MAX_VALUE_BYTES + 1)),
        Some(ValueProblem::TooLong)
    );
    assert_eq!(value_problem(" "), None);
}

#[test]
fn the_quote_scanner_finds_placeholders_a_shell_would_not_expand() {
    let cases: [(&str, Vec<&str>); 9] = [
        ("echo '{{a}}' \"{{b}}\" {{c}}", vec!["a"]),
        ("echo \"it's {{a}}\"", vec![]),
        ("echo it\\'s {{a}}", vec![]),
        ("echo $'x {{a}}' {{b}}", vec!["a"]),
        ("echo $'it\\'s {{a}}'", vec!["a"]),
        ("echo 'a' {{b}} 'c {{d}}'", vec!["d"]),
        ("echo \"$'{{a}}'\"", vec![]),
        ("echo '\\' {{a}}", vec![]),
        ("echo \\{{a}} '{{b}}'", vec!["b"]),
    ];
    for (command, expected) in cases {
        assert_eq!(
            single_quoted_placeholders(command, None),
            expected,
            "{command}"
        );
    }
}

#[test]
fn resolve_fills_steps_env_and_folder() {
    let mut job = job(&["deploy {{target}} --token \"{{token}}\"", "echo done"]);
    job.steps[1].policy = Policy::Continue;
    job.env = vec![env("AUTH", "Bearer {{token}}"), env("TARGET", "{{target}}")];
    job.cwd = "~/apps/{{target}}".to_string();
    job.variables = vec![secret("token")];
    let resolved = resolve(
        &job,
        &values(&[("target", "prod"), ("token", "hunter22"), ("unused", "x")]),
        "/Users/me",
    )
    .unwrap();
    assert_eq!(
        resolved.steps,
        vec![
            ResolvedStep {
                command: "deploy prod --token \"${RUSTLE_SECRET_token}\"".to_string(),
                policy: Policy::Stop,
            },
            ResolvedStep {
                command: "echo done".to_string(),
                policy: Policy::Continue,
            },
        ]
    );
    assert_eq!(
        resolved.env,
        values(&[
            ("AUTH", "Bearer hunter22"),
            ("TARGET", "prod"),
            ("RUSTLE_SECRET_token", "hunter22"),
        ])
    );
    assert_eq!(resolved.cwd, "/Users/me/apps/prod");
    assert_eq!(resolved.secrets, vec!["hunter22".to_string()]);
    assert!(
        resolved
            .steps
            .iter()
            .all(|step| !step.command.contains("hunter22"))
    );
}

#[test]
fn a_secret_only_used_in_the_environment_is_not_exported_again() {
    let mut job = job(&["./deploy"]);
    job.env = vec![env("API_TOKEN", "{{token}}")];
    job.variables = vec![secret("token")];
    let resolved = resolve(&job, &values(&[("token", "abcd")]), "/h").unwrap();
    assert_eq!(resolved.env, values(&[("API_TOKEN", "abcd")]));
    assert_eq!(resolved.secrets, vec!["abcd".to_string()]);
}

#[test]
fn resolve_expands_home_and_refuses_relative_folders() {
    let folder = |cwd: &str, value: &str| {
        let mut job = job(&["true {{x}}"]);
        job.cwd = cwd.to_string();
        resolve(&job, &values(&[("x", value)]), "/Users/me/").map(|resolved| resolved.cwd)
    };
    assert_eq!(folder("", "1"), Ok("/Users/me/".to_string()));
    assert_eq!(folder("~", "1"), Ok("/Users/me/".to_string()));
    assert_eq!(folder("~/a", "1"), Ok("/Users/me/a".to_string()));
    assert_eq!(folder("/srv", "1"), Ok("/srv".to_string()));
    assert_eq!(folder("{{x}}", "/opt/app"), Ok("/opt/app".to_string()));
    assert_eq!(folder("{{x}}", "~/app"), Ok("/Users/me/app".to_string()));
    assert_eq!(
        folder("{{x}}/sub", "rel"),
        Err(vec![ResolveError::CwdRelative("rel/sub".to_string())])
    );
}

#[test]
fn resolve_reports_every_unusable_value() {
    let job = job(&["echo {{a}} {{b}} {{c}} {{d}}"]);
    let errors = resolve(
        &job,
        &values(&[("a", ""), ("b", "x\ny"), ("d", "fine")]),
        "/h",
    )
    .unwrap_err();
    assert_eq!(
        errors,
        vec![
            ResolveError::Value {
                name: "a".to_string(),
                problem: ValueProblem::Empty
            },
            ResolveError::Value {
                name: "b".to_string(),
                problem: ValueProblem::Multiline
            },
            ResolveError::Value {
                name: "c".to_string(),
                problem: ValueProblem::Empty
            },
        ]
    );
}

#[test]
fn windows_writes_a_placeholder_with_doubled_braces_because_a_backslash_is_a_path() {
    for shell in StepShell::ALL.map(Some) {
        let bindings = [bind("name", "value", false)];
        let render = |text: &str| render_command(text, &bindings, shell).unwrap();
        assert_eq!(
            render(r"copy C:\builds\{{name}} ."),
            r"copy C:\builds\value ."
        );
        assert_eq!(render("echo {{{{name}}}} {{name}}"), "echo {{name}} value");
        assert_eq!(render("{{{{{name}}}}}"), "{{{name}}}");
        assert_eq!(render("{{{name}}}"), "{value}");
        assert_eq!(render("{{{{name}}"), "{{value");
        assert_eq!(render("{{{{a-b}}}}"), "{{{{a-b}}}}");
        assert!(placeholders("{{{{name}}}}", shell).is_empty());
        assert_eq!(placeholders(r"C:\{{a}}\{{b}}", shell), ["a", "b"]);
    }
    assert_eq!(placeholders("{{{{name}}}}", None), ["name"]);
}

#[test]
fn each_shell_gets_its_own_reference_to_a_secret() {
    let bindings = [bind("token", "s3cr3t!", true)];
    for (shell, expected) in [
        (StepShell::PowerShell, "tool \"${env:RUSTLE_SECRET_token}\""),
        (
            StepShell::WindowsPowerShell,
            "tool \"${env:RUSTLE_SECRET_token}\"",
        ),
        (StepShell::CommandPrompt, "tool %RUSTLE_SECRET_token%"),
        (StepShell::GitBash, "tool ${RUSTLE_SECRET_token}"),
    ] {
        for command in ["tool {{token}}", "tool {{TOKEN}}"] {
            assert_eq!(
                render_command(command, &bindings, Some(shell)).unwrap(),
                expected
            );
        }
        assert_eq!(
            render_value("{{token}}", &bindings, Some(shell)).unwrap(),
            "s3cr3t!"
        );
    }
    assert!(render_command("tool {{TOKEN}}", &bindings, None).is_err());
}

#[test]
fn powershell_reads_a_secret_and_the_text_around_it_as_one_argument() {
    let bindings = [bind("a", "s3cr3t", true), bind("b", "plain", false)];
    for (command, expected) in [
        ("tool -p{{a}} x", "tool -p\"A\" x"),
        ("tool --user=me:{{a}}@host", "tool --user=me:\"A@host\""),
        (r"type {{a}}\{{b}}.txt;ls", "type \"A\\plain.txt\";ls"),
        ("tool {{a}}{{a}}", "tool \"AA\""),
        ("tool \"{{a}} b\" 'c' {{b}}", "tool \"A b\" 'c' plain"),
        ("$x = {{a}}, ({{a}})", "$x = \"A\", (\"A\")"),
        ("echo `\"{{a}}", "echo `\"\"A\""),
        ("tool {{b}}", "tool plain"),
        ("curl -H \"Bearer \"{{a}} x", "curl -H \"Bearer A\" x"),
        ("curl -H 'Bearer '{{a}}", "curl -H \"Bearer A\""),
        ("tool 'c' 'it''s $5 '{{a}}", "tool 'c' \"it's `$5 A\""),
        ("tool 'c' {{a}}", "tool 'c' \"A\""),
        ("tool “a ”{{a}}", "tool “a A\""),
        ("tool {{a}}\"/x y\" z", "tool \"A/x y\" z"),
        ("tool {{a}}\"b\"\"c\"/d", "tool \"Ab`\"c/d\""),
        ("tool {{a}}'/$x `\"' z", "tool \"A/`$x ```\"\" z"),
        ("tool \"a \"{{a}}' b'{{a}},c", "tool \"a A bA\",c"),
        ("\"{{a}}\".Length", "\"A\".Length"),
        ("tool \"`{{a}}\"{{a}}", "tool \"`AA\""),
    ] {
        for shell in [StepShell::PowerShell, StepShell::WindowsPowerShell] {
            assert_eq!(
                render_command(command, &bindings, Some(shell)).unwrap(),
                expected.replace('A', "${env:RUSTLE_SECRET_a}"),
                "{command}"
            );
        }
    }
}

#[test]
fn the_quote_scanner_follows_the_rules_of_each_shell() {
    let powershell: [(&str, Vec<&str>); 10] = [
        ("echo '{{a}}' \"{{b}}\" {{c}}", vec!["a"]),
        ("echo 'it''s {{a}}' {{b}}", vec!["a"]),
        ("echo \"it's {{a}}\"", vec![]),
        ("echo it`'s {{a}}", vec![]),
        ("echo \"a `\" ' {{a}}\"", vec![]),
        (r"cd 'C:\' ; echo {{a}}", vec![]),
        ("echo ‘{{a}}’ “{{b}}”", vec!["a"]),
        ("echo '`' {{a}}", vec![]),
        ("echo '{{{{a}}}} {{b}}'", vec!["b"]),
        ("echo \"a \"\" ' {{a}}\"", vec![]),
    ];
    for shell in [StepShell::PowerShell, StepShell::WindowsPowerShell] {
        for (command, expected) in &powershell {
            assert_eq!(
                single_quoted_placeholders(command, Some(shell)),
                *expected,
                "{command}"
            );
        }
    }
    assert_eq!(
        single_quoted_placeholders("echo 'it\\' {{a}} '{{b}}'", Some(StepShell::GitBash)),
        ["b"]
    );
    assert!(single_quoted_placeholders("echo '{{a}}'", Some(StepShell::CommandPrompt)).is_empty());
}

#[test]
fn folders_of_windows_jobs_follow_windows() {
    let folder = |shell: StepShell, cwd: &str| {
        let mut job = job(&["true {{x}}"]);
        job.shell = Some(shell);
        job.cwd = cwd.to_string();
        resolve(&job, &values(&[("x", r"D:\work")]), r"C:\Users\me\").map(|resolved| resolved.cwd)
    };
    for shell in StepShell::ALL {
        for (cwd, expected) in [
            ("", r"C:\Users\me\"),
            ("~", r"C:\Users\me\"),
            (r"~\a b", r"C:\Users\me\a b"),
            ("~/a", r"C:\Users\me\a"),
            (r"C:\srv", r"C:\srv"),
            ("c:/srv", "c:/srv"),
            (r"{{x}}\{{X}}", r"D:\work\D:\work"),
        ] {
            assert_eq!(folder(shell, cwd), Ok(expected.to_string()), "{cwd}");
        }
        for relative in ["srv", r"\srv", "/srv", "C:srv", "~me"] {
            assert_eq!(
                folder(shell, relative),
                Err(vec![ResolveError::CwdRelative(relative.to_string())])
            );
        }
        for shared in [r"\\server\share", "//server/share"] {
            let expected = match shell {
                StepShell::CommandPrompt => {
                    Err(vec![ResolveError::CwdNetworkInCmd(shared.to_string())])
                }
                _ => Ok(shared.to_string()),
            };
            assert_eq!(folder(shell, shared), expected, "{shell:?}");
        }
    }
}

#[test]
fn command_prompt_refuses_secrets_it_would_run() {
    let run = |shell: StepShell, commands: &[&str], value: &str| {
        let mut job = job(commands);
        job.shell = Some(shell);
        job.env = vec![env("TOKEN", "{{token}}")];
        job.variables = vec![secret("token")];
        resolve(&job, &values(&[("token", value)]), r"C:\Users\me")
    };
    for value in ["a&b", "a|b", "a<b", "a>b", "a^b", "a\"b", "a%b", "a!b"] {
        assert_eq!(
            run(StepShell::CommandPrompt, &["tool {{token}}"], value),
            Err(vec![ResolveError::Value {
                name: "token".to_string(),
                problem: ValueProblem::UnsafeInCmd,
            }]),
            "{value}"
        );
        assert!(run(StepShell::CommandPrompt, &["tool"], value).is_ok());
        for shell in [
            StepShell::PowerShell,
            StepShell::WindowsPowerShell,
            StepShell::GitBash,
        ] {
            assert!(run(shell, &["tool {{token}}"], value).is_ok());
        }
    }
    let plain = "hunter22 (it's) = $x ; 'y' `z` ñ €";
    let resolved = run(StepShell::CommandPrompt, &["tool {{Token}}"], plain).unwrap();
    assert_eq!(resolved.steps[0].command, "tool %RUSTLE_SECRET_token%");
    assert_eq!(resolved.env[1].1, plain);
}

#[test]
fn secrets_are_masked_in_output_unless_too_short() {
    let secrets = vec![
        "abc".to_string(),
        "hunter22".to_string(),
        "hunter".to_string(),
    ];
    assert_eq!(
        mask_secrets("token=hunter22 short=abc again hunter", &secrets),
        format!("token={MASK} short=abc again {MASK}")
    );
    assert!(matches!(
        mask_secrets("nothing here", &secrets),
        std::borrow::Cow::Borrowed(_)
    ));
    assert_eq!(
        mask_secrets("ñandú ✓", &["ñandú".to_string()]),
        format!("{MASK} ✓")
    );
}
