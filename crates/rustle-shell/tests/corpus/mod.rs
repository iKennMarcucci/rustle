use rustle_shell::{Language, SpanKind, analyze};

pub const POWERSHELL: &str = include_str!("../fixtures/powershell.txt");
pub const CMD: &str = include_str!("../fixtures/cmd.txt");
const NEW_LINE: char = '\u{2424}';
const TAB: char = '\u{2409}';

#[derive(Debug, Default)]
pub struct Entry {
    pub text: String,
    pub mark: char,
    pub spans: String,
    pub names: String,
    pub shell_spans: Option<String>,
    pub shell_names: Option<String>,
    pub newest: bool,
}

pub fn entries(source: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for line in source.lines() {
        if let Some(text) = line.strip_prefix("> ") {
            entries.push(Entry {
                text: text.replace(NEW_LINE, "\n").replace(TAB, "\t"),
                ..Entry::default()
            });
            continue;
        }
        let entry = entries.last_mut().unwrap();
        if let Some(names) = line.strip_prefix("~=") {
            entry.shell_names = Some(squeeze(names));
        } else if let Some(spans) = line.strip_prefix('~') {
            entry.shell_spans = Some(squeeze(spans));
        } else if let Some(names) = line.strip_prefix('=') {
            entry.names = squeeze(names);
        } else if line == "* 7" {
            entry.newest = true;
        } else {
            entry.mark = line.chars().next().unwrap();
            entry.spans = squeeze(&line[1..]);
        }
    }
    entries
}

pub fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn show(text: &str) -> String {
    text.replace('\n', "\u{2424}").replace('\t', "\u{2409}")
}

pub fn read(text: &str, language: Language) -> (bool, String, String) {
    let analysis = analyze(text, language);
    let spans: Vec<String> = analysis
        .spans
        .iter()
        .map(|span| format!("{}:{}", tag(span.kind), &text[span.range.clone()]))
        .collect();
    let names: Vec<String> = analysis
        .commands
        .iter()
        .map(|command| {
            let raw = &text[command.range.clone()];
            match command.name.as_deref() {
                Some(name) if name == raw => raw.to_string(),
                name => format!("{raw}=>{}", name.unwrap_or_default()),
            }
        })
        .collect();
    (
        analysis.complete,
        squeeze(&show(&spans.join(" "))),
        squeeze(&show(&names.join(" | "))),
    )
}

fn tag(kind: SpanKind) -> char {
    match kind {
        SpanKind::Command => 'C',
        SpanKind::Function => 'F',
        SpanKind::Argument => 'A',
        SpanKind::Option => 'O',
        SpanKind::Keyword => 'K',
        SpanKind::Assignment => 'V',
        SpanKind::String => 'S',
        SpanKind::Expansion => 'E',
        SpanKind::Operator => 'P',
        SpanKind::Redirection => 'R',
        SpanKind::Heredoc => 'H',
        SpanKind::Comment => '#',
    }
}
