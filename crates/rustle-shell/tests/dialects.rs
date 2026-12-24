#![allow(clippy::unwrap_used, clippy::expect_used)]

#[allow(dead_code)]
mod corpus;

use corpus::{CMD, POWERSHELL, entries, read};
use rustle_shell::{Language, ShellKind, analyze, typed_words};

fn check(source: &str, language: Language) {
    let entries = entries(source);
    assert!(entries.len() >= 150);
    let wrong: Vec<String> = entries
        .iter()
        .filter_map(|entry| {
            let (complete, spans, names) = read(&entry.text, language);
            let expected = entry.names.replace('?', "");
            let names_match = names.replace('?', "") == expected;
            (complete != (entry.mark != '-') || spans != entry.spans || !names_match)
                .then(|| format!("{entry:?}\n  got {complete} {spans}\n  = {names}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn powershell_lines_read_as_powershell_reads_them() {
    check(POWERSHELL, Language::PowerShell);
}

#[test]
fn cmd_lines_read_as_cmd_reads_them() {
    check(CMD, Language::Cmd);
}

#[test]
fn any_input_gives_ordered_spans_on_character_boundaries() {
    let pieces = [
        "\"",
        "'",
        "$(",
        ")",
        "(",
        "`",
        "é",
        "🦀",
        "@'",
        "@\"",
        "\n",
        "{",
        "}",
        "@{",
        "[",
        "]",
        "if ",
        "for ",
        " in ",
        ";",
        "else",
        "#",
        " ",
        "%",
        "${",
        "|",
        "&&",
        "=",
        "%i",
        " do ",
        "-eq",
        "<#",
        "#>",
        "\t",
        ">",
        "^",
        "&",
        "rem ",
        "::",
        "--%",
        "$x",
        ".",
        "‘",
        "–",
        "/f",
        "function ",
        "switch ",
        "try",
        "catch",
        "\\",
        ",",
        "1",
        "echo",
        "2>",
        "\r",
        "call ",
        "class A",
        "%~nxi",
        "%A:b=",
        "?",
        ":",
        "*",
        "param(",
        "[a",
        "-a:",
        "$env:x",
        "begin ",
        "using ",
        "data ",
        "enum E",
        "while ",
        "do {",
        "trap ",
        "1..",
        ".5",
        "@x",
        "if exist ",
        "usebackq",
        "not ",
        "== ",
        "%~$P:i",
        "-",
        "+",
        "0x",
        "e5",
        "kb",
        "“",
        "’",
        "—",
        "u{",
        "${a}",
        "$é",
        "é-",
        "-é",
        "[é]",
        "@é",
        "foreach ($x in ",
        "finally",
        "-split",
        "-file ",
        ":a ",
        "static ",
        "?.",
        "??=",
        "!",
        "~/",
        "\u{a0}",
    ];
    let mut seed = 0x2545_f491_u64;
    let mut next = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize
    };
    for _ in 0..30_000 {
        let length = next() % 30;
        let text: String = (0..length).map(|_| pieces[next() % pieces.len()]).collect();
        for (language, kind) in [
            (Language::PowerShell, ShellKind::PowerShell),
            (Language::Cmd, ShellKind::Cmd),
        ] {
            let analysis = analyze(&text, language);
            let mut end = 0;
            for span in &analysis.spans {
                assert!(span.range.start >= end, "overlap in {text:?}: {analysis:?}");
                assert!(text.get(span.range.clone()).is_some(), "{text:?}");
                end = span.range.end;
            }
            for word in &analysis.commands {
                assert!(text.get(word.range.clone()).is_some(), "{text:?}");
            }
            for word in typed_words(&text, kind).unwrap_or_default() {
                assert!(text.get(word.range.clone()).is_some(), "{text:?}");
            }
        }
    }
}

fn on_a_small_stack(read: impl FnOnce() + Send + 'static) {
    let thread = std::thread::Builder::new().stack_size(1024 * 1024);
    thread.spawn(read).unwrap().join().unwrap();
}

#[test]
fn commands_nested_in_for_loops_are_read_to_a_depth() {
    let text = "for /f %a in ('for /f %b in ^('foo %a'^) do bar') do baz";
    let names: Vec<String> = analyze(text, Language::Cmd)
        .commands
        .into_iter()
        .filter_map(|word| word.name)
        .collect();
    assert_eq!(names, ["foo", "bar", "baz"]);
    on_a_small_stack(|| {
        for depth in [100, 2_000, 10_000] {
            let open = "for /f %a in ('".repeat(depth);
            let close = "'".repeat(depth);
            assert!(!analyze(&open, Language::Cmd).complete);
            analyze(&format!("{open}x{close})"), Language::Cmd);
        }
    });
}

#[test]
fn deep_and_long_input_ends() {
    on_a_small_stack(read_deep_and_long_input);
}

fn read_deep_and_long_input() {
    for piece in [
        "(",
        "{",
        "$(",
        "\"$(",
        "@{a=",
        "$x=",
        "[",
        "$x[",
        "if(",
        "&",
        "^",
        "-not ",
        "a,",
        "call ",
        "else ",
        "if a==b ",
        "return ",
        "[a(",
        "!",
        "1-",
        "1..",
        "for /f %a in ('",
    ] {
        let text = piece.repeat(20_000);
        analyze(&text, Language::PowerShell);
        analyze(&text, Language::Cmd);
    }
    let script = "echo a 1.5 %b% | foreach { $_ + 1 } # c\n".repeat(10_000);
    assert!(analyze(&script, Language::PowerShell).complete);
    assert!(analyze(&script, Language::Cmd).complete);
}
