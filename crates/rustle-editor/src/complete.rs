mod commands;
mod generate;
mod listing;
mod paths;
mod walk;
mod windows;
mod words;

use std::cmp::Reverse;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

pub use commands::{CommandEntry, Commands};
pub use generate::{MAKE_TARGETS, SSH_HOSTS, package_files};
pub use listing::Listing;
pub use windows::means_something_else;
pub use words::Quote;

use rustle_shell::ShellKind;

use crate::specs::{Arg, Generator, Opt, Spec, Suggestion};
use paths::{Place, Written, is_path};
use walk::{Context, SpecContext};
use windows::Target;
use words::Word;

pub const MAX_ITEMS: usize = 50;
const DEFAULT_PRIORITY: u8 = 50;
const KNOWN_PRIORITY: u8 = 51;
const CURSOR_MARK: &str = "{cursor}";
const SPECIAL: &[char] = &[
    ' ', '\t', '\n', '\'', '"', '\\', '$', '`', '!', '&', ';', '|', '(', ')', '<', '>', '*', '?',
    '[', ']', '{', '}', '#', '~', '=', '%', '^',
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Subcommand,
    Value,
    Folder,
    File,
    Option,
    Alias,
    Function,
    Command,
    Builtin,
    Keyword,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub label: String,
    pub detail: Option<String>,
    pub insert: String,
    pub caret: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub range: Range<usize>,
    pub query: String,
    pub style: Option<Quote>,
    pub items: Vec<Item>,
    pub generators: Vec<Generator>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub folder: bool,
}

pub struct Request<'a> {
    pub text: &'a str,
    pub cursor: usize,
    pub cwd: &'a Path,
    pub home: &'a Path,
    pub comments: bool,
}

pub trait Sources {
    /// Returns the names the shell can run.
    ///
    /// # Returns
    /// The command set.
    fn commands(&self) -> &Commands;

    /// Returns the spec stored under a command name or `loadSpec` key.
    ///
    /// # Arguments
    /// * `key` - The name or key.
    ///
    /// # Returns
    /// The spec, or `None`.
    fn spec(&self, key: &str) -> Option<Arc<Spec>>;

    /// Returns a command's one-line description without loading its whole spec when possible.
    ///
    /// # Arguments
    /// * `name` - The command name.
    ///
    /// # Returns
    /// The description, or `None`.
    fn describe(&self, name: &str) -> Option<String> {
        self.spec(name).and_then(|spec| spec.description.clone())
    }

    /// Lists a folder.
    ///
    /// # Arguments
    /// * `folder` - An absolute folder.
    ///
    /// # Returns
    /// Its entries, empty when it cannot be read.
    fn files(&self, folder: &Path) -> Vec<FileEntry>;

    /// Lists a folder in the order suggestions are searched.
    ///
    /// # Arguments
    /// * `folder` - An absolute folder.
    ///
    /// # Returns
    /// Its entries, and which of them the system hides.
    fn listing(&self, folder: &Path) -> Arc<Listing> {
        Arc::new(Listing::new(self.files(folder), Vec::new()))
    }

    /// Reads a variable of the environment, as a path may start with one.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Returns
    /// The value, or `None` when it is not known here.
    fn variable(&self, _name: &str) -> Option<String> {
        None
    }

    /// Tells where Git Bash keeps the files it shows under `/`.
    ///
    /// # Returns
    /// The folder of Windows, or `None` for a shell whose paths are those of the system.
    fn git_bash_root(&self) -> Option<&str> {
        None
    }

    /// Returns the latest output of a generator run in the pane's folder.
    ///
    /// # Arguments
    /// * `script` - The generator's command line.
    ///
    /// # Returns
    /// The output, or `None` when it has not run yet.
    fn output(&self, _script: &[String]) -> Option<Arc<str>> {
        None
    }
}

struct Scene<'a> {
    kind: ShellKind,
    request: &'a Request<'a>,
    sources: &'a dyn Sources,
    raw: &'a str,
    target: Target,
    wildcards: bool,
}

struct Candidate {
    kind: Kind,
    names: Vec<String>,
    label: Option<String>,
    detail: Option<String>,
    insert: Option<String>,
    written: Written,
    priority: u8,
    order: usize,
    suffix: &'static str,
    exact_case: bool,
}

impl Candidate {
    /// Builds a candidate matched and inserted by its names.
    ///
    /// # Arguments
    /// * `kind` - What it is.
    /// * `names` - Its names; the first is shown.
    /// * `detail` - Its description.
    /// * `suffix` - What follows it once accepted.
    ///
    /// # Returns
    /// The candidate with the default priority.
    fn new(kind: Kind, names: Vec<String>, detail: Option<String>, suffix: &'static str) -> Self {
        Self {
            kind,
            names,
            label: None,
            detail,
            insert: None,
            written: Written::Typed,
            priority: DEFAULT_PRIORITY,
            order: 0,
            suffix,
            exact_case: false,
        }
    }
}

/// Computes the suggestions for the word under the cursor in zsh or bash.
///
/// # Arguments
/// * `request` - The editor text, caret and the pane's folders.
/// * `sources` - Commands, specs and files.
///
/// # Returns
/// The replacement range and ranked items, or `None` inside a comment or a heredoc body.
pub fn complete(request: &Request<'_>, sources: &dyn Sources) -> Option<Completion> {
    complete_in(ShellKind::Other, request, sources)
}

/// Computes the suggestions for the word under the cursor, split and quoted as a shell does it.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `request` - The editor text, caret and the pane's folders.
/// * `sources` - Commands, specs and files.
///
/// # Returns
/// The replacement range and ranked items, or `None` where no command is being typed.
pub fn complete_in(
    kind: ShellKind,
    request: &Request<'_>,
    sources: &dyn Sources,
) -> Option<Completion> {
    let line = match kind {
        ShellKind::PowerShell | ShellKind::Cmd => {
            windows::split(kind, request.text, request.cursor)
        }
        ShellKind::Zsh | ShellKind::Bash | ShellKind::Other => {
            words::split(request.text, request.cursor, request.comments)
        }
    }?;
    let mut current = line.current;
    let commands = sources.commands();
    let wildcards = kind == ShellKind::PowerShell
        && (current.redirect || windows::reads_wildcards(&line.words, commands));
    if wildcards {
        current.text = windows::literal_path(&current.text);
    }
    let mut range = current.range.clone();
    let mut query = current.text.clone();
    let mut generators = Vec::new();
    let context = walk::context(kind, &line.words, &current, sources);
    let command = matches!(context, Context::Command);
    let on_windows = matches!(kind, ShellKind::PowerShell | ShellKind::Cmd);
    let mut scene = Scene {
        kind,
        request,
        sources,
        raw: request.text.get(range.clone())?,
        target: match on_windows && !current.redirect {
            true => windows::target(kind, request.text, &line.words, commands),
            false => Target::Shell,
        },
        wildcards,
    };
    let candidates = match context {
        Context::Command => command_candidates(&query, &scene),
        Context::Files => {
            let folders =
                on_windows && !current.redirect && windows::takes_folders(&line.words, commands);
            path_candidates(&query, &scene, &|entry| entry.folder || !folders)
        }
        Context::Spec(context) => {
            let mut found = Vec::new();
            if let Some((offset, option, value)) = inline_value(&context, request.text, &current) {
                range.start += offset;
                scene.raw = &scene.raw[offset..];
                query = value;
                if let Some(arg) = option.args.first() {
                    let root = context.node.root();
                    found = value_candidates(arg, root, false, &query, &scene, &mut generators);
                }
            } else {
                found = spec_candidates(&context, &query, &scene, &mut generators);
            }
            found
        }
    };
    let mut items = rank(&scene, candidates, &query, current.quote);
    if command && kind == ShellKind::PowerShell {
        for item in &mut items {
            let insert = std::mem::take(&mut item.insert);
            item.insert = windows::invoked(&request.text[..range.start], insert);
        }
    }
    Some(Completion {
        range,
        query,
        style: current.quote,
        items,
        generators,
    })
}

/// Finds an `--option=value` word whose value is being typed.
///
/// # Arguments
/// * `context` - The spec context.
/// * `text` - The editor text.
/// * `current` - The word under the cursor.
///
/// # Returns
/// The byte offset of the value inside the word, the option and the typed value.
fn inline_value(context: &SpecContext, text: &str, current: &Word) -> Option<(usize, Opt, String)> {
    if !context.options_allowed || !current.text.starts_with('-') || context.pending.is_some() {
        return None;
    }
    let (name, value) = current.text.split_once('=')?;
    let option = context
        .node
        .spec()
        .options
        .iter()
        .chain(&context.options)
        .find(|option| option.names.iter().any(|known| known == name))?
        .clone();
    let raw = text.get(current.range.clone())?;
    let offset = raw.find('=')? + 1;
    Some((offset, option, value.to_string()))
}

/// Lists the commands that could start the word.
///
/// # Arguments
/// * `query` - The typed word.
/// * `scene` - The command set, and the folders for path-like words.
///
/// # Returns
/// The candidates.
fn command_candidates(query: &str, scene: &Scene<'_>) -> Vec<Candidate> {
    if is_path(scene.kind, query) {
        return path_candidates(query, scene, &|_| true);
    }
    let lower = query.to_lowercase();
    let commands = scene.sources.commands();
    let mut found: Vec<Candidate> = commands
        .entries()
        .iter()
        .filter(|entry| continues(&entry.name, &lower))
        .map(|entry| {
            let described = match &entry.detail {
                None if entry.kind == Kind::Command => describe(scene, &entry.name),
                _ => None,
            };
            let known = described.is_some();
            let detail = described.or_else(|| entry.detail.clone());
            let mut candidate = Candidate::new(entry.kind, vec![entry.name.clone()], detail, " ");
            if known {
                candidate.priority = KNOWN_PRIORITY;
            }
            candidate
        })
        .collect();
    if scene.kind == ShellKind::Cmd {
        found.extend(path_candidates(query, scene, &|entry| {
            !entry.folder && commands.runs(&entry.name)
        }));
    }
    found
}

/// Describes a program, unless Windows has another one by that name.
///
/// # Arguments
/// * `scene` - The shell and its specs.
/// * `name` - The name.
///
/// # Returns
/// The description, or `None`.
fn describe(scene: &Scene<'_>, name: &str) -> Option<String> {
    match scene.kind {
        ShellKind::PowerShell | ShellKind::Cmd if windows::means_something_else(name) => None,
        ShellKind::PowerShell | ShellKind::Cmd => scene
            .sources
            .describe(name)
            .or_else(|| scene.sources.describe(&name.to_lowercase())),
        _ => scene.sources.describe(name),
    }
}

/// Tells whether a name goes on from typed text, whatever the case.
///
/// # Arguments
/// * `name` - The name.
/// * `lower` - The typed text in lower case.
///
/// # Returns
/// True when it starts with the text.
fn continues(name: &str, lower: &str) -> bool {
    let mut letters = name.chars().flat_map(char::to_lowercase);
    lower.chars().all(|letter| letters.next() == Some(letter))
}

/// Lists the subcommands, options and argument values a spec allows here.
///
/// # Arguments
/// * `context` - Where the walk ended.
/// * `query` - The typed word.
/// * `scene` - Commands and files.
/// * `generators` - Collects the generators to run.
///
/// # Returns
/// The candidates.
fn spec_candidates(
    context: &SpecContext,
    query: &str,
    scene: &Scene<'_>,
    generators: &mut Vec<Generator>,
) -> Vec<Candidate> {
    if let Some(arg) = &context.pending {
        let root = context.node.root();
        return value_candidates(arg, root, false, query, scene, generators);
    }
    if context.options_allowed && query.starts_with('-') {
        return option_candidates(&context.options);
    }
    let spec = context.node.spec();
    let mut found = Vec::new();
    if context.subcommands {
        found.extend(
            spec.subcommands
                .iter()
                .filter(|sub| !sub.hidden)
                .map(|sub| {
                    let mut candidate = Candidate::new(
                        Kind::Subcommand,
                        sub.names.clone(),
                        sub.description.clone(),
                        " ",
                    );
                    candidate.priority = sub.priority.unwrap_or(DEFAULT_PRIORITY);
                    candidate.insert = sub.insert.clone();
                    candidate.exact_case = true;
                    candidate
                }),
        );
        if context.node.is_root() {
            found.extend(spec.additional.iter().filter_map(suggestion_candidate));
        }
    }
    if let Some(arg) = &context.arg {
        let root = context.node.root();
        found.extend(value_candidates(arg, root, true, query, scene, generators));
    }
    if found.is_empty() && context.options_allowed && query.is_empty() {
        return option_candidates(&context.options);
    }
    found
}

/// Turns options into candidates.
///
/// # Arguments
/// * `options` - The options still allowed.
///
/// # Returns
/// One candidate per option, shown with all its names.
fn option_candidates(options: &[Opt]) -> Vec<Candidate> {
    options
        .iter()
        .filter(|option| !option.hidden)
        .map(|option| {
            let separated = option.separator.is_some() && !option.args.is_empty();
            let mut candidate = Candidate::new(
                Kind::Option,
                option.names.clone(),
                option.description.clone(),
                if separated { "" } else { " " },
            );
            if separated {
                candidate.insert = option
                    .separator
                    .as_ref()
                    .map(|separator| format!("{}{separator}", option.names[0]));
            }
            candidate.label = Some(option.names.join(", "));
            candidate.priority = option.priority.unwrap_or(DEFAULT_PRIORITY);
            candidate.exact_case = true;
            candidate
        })
        .collect()
}

/// Turns a static suggestion into a candidate.
///
/// # Arguments
/// * `suggestion` - The suggestion.
///
/// # Returns
/// The candidate, or `None` when hidden.
fn suggestion_candidate(suggestion: &Suggestion) -> Option<Candidate> {
    if suggestion.hidden {
        return None;
    }
    let mut candidate = Candidate::new(
        Kind::Value,
        suggestion.names.clone(),
        suggestion.description.clone(),
        " ",
    );
    candidate.insert = suggestion.insert.clone();
    candidate.priority = suggestion.priority.unwrap_or(DEFAULT_PRIORITY);
    Some(candidate)
}

/// Lists the values an argument accepts.
///
/// # Arguments
/// * `arg` - The argument.
/// * `root` - The command's spec, for the generators Rustle provides itself.
/// * `positional` - Whether the argument is a positional one rather than an option's value.
/// * `query` - The typed value.
/// * `scene` - Commands, files and generator output.
/// * `generators` - Collects the argument's runnable generators.
///
/// # Returns
/// The candidates.
fn value_candidates(
    arg: &Arg,
    root: &Spec,
    positional: bool,
    query: &str,
    scene: &Scene<'_>,
    generators: &mut Vec<Generator>,
) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = arg
        .suggestions
        .iter()
        .filter_map(suggestion_candidate)
        .collect();
    if arg.command {
        found.extend(command_candidates(query, scene));
    }
    let mut templates = arg.templates;
    let known = generate::builtin_templates(root, arg);
    templates.files |= known.files;
    templates.folders |= known.folders;
    let builtin = generate::builtin(root, arg);
    let computed = arg
        .generators
        .iter()
        .chain(&builtin)
        .any(generate::runnable);
    for generator in arg.generators.iter().chain(&builtin) {
        templates.files |= generator.templates.files;
        templates.folders |= generator.templates.folders;
        if !generate::runnable(generator) {
            continue;
        }
        if let Some(output) = scene.sources.output(&generator.script) {
            let values =
                generate::parse(generator, &output, arg.name.as_deref().unwrap_or_default());
            found.extend(values.into_iter().enumerate().map(|(order, value)| {
                let mut candidate =
                    Candidate::new(Kind::Value, vec![value.name], value.description, " ");
                candidate.order = order + 1;
                candidate
            }));
        }
        generators.push(generator.clone());
    }
    if templates.files || templates.folders {
        found.extend(path_candidates(query, scene, &|entry| {
            entry.folder || templates.files
        }));
    } else if is_path(scene.kind, query) || (positional && !computed && has_no_values(arg)) {
        found.extend(path_candidates(query, scene, &|_| true));
    }
    found
}

/// Tells whether an argument names no values of its own, as when its spec lists them in code Rustle cannot run.
///
/// # Arguments
/// * `arg` - The argument.
///
/// # Returns
/// True when it is not a command and has no visible suggestion; files and folders are offered then, as shells do.
fn has_no_values(arg: &Arg) -> bool {
    !arg.command && arg.suggestions.iter().all(|suggestion| suggestion.hidden)
}

/// Lists the files and folders that complete a path.
///
/// # Arguments
/// * `query` - The typed path.
/// * `scene` - The shell, its folders and what lists them.
/// * `wanted` - Tells which ones may be offered.
///
/// # Returns
/// The best candidates, matched and inserted with the typed folder part.
fn path_candidates(
    query: &str,
    scene: &Scene<'_>,
    wanted: &dyn Fn(&FileEntry) -> bool,
) -> Vec<Candidate> {
    if scene.kind == ShellKind::Cmd && query.starts_with('/') {
        return Vec::new();
    }
    let place = Place::new(scene, query);
    let Some(folder) = &place.folder else {
        return Vec::new();
    };
    let listing = scene.sources.listing(folder);
    let dots = !matches!(scene.kind, ShellKind::PowerShell | ShellKind::Cmd);
    listing
        .best(place.prefix, !query.is_empty(), dots, wanted)
        .into_iter()
        .map(|entry| {
            let (kind, suffix) = if entry.folder {
                (Kind::Folder, place.separator)
            } else {
                (Kind::File, " ")
            };
            let label = if entry.folder {
                format!("{}{}", entry.name, place.separator)
            } else {
                entry.name.clone()
            };
            let name = format!("{}{}", place.typed, entry.name);
            let mut candidate = Candidate::new(kind, vec![name], None, suffix);
            candidate.label = Some(label);
            candidate.written = match &place.written {
                Written::Path(folder) => Written::Path(format!("{folder}{}", entry.name)),
                written => written.clone(),
            };
            candidate
        })
        .collect()
}

/// Writes a value so the shell reads it back unchanged, in the word's quoting style.
///
/// # Arguments
/// * `value` - The value.
/// * `style` - The quote the word opened with, if any.
/// * `close` - Whether to close the quote.
///
/// # Returns
/// The shell text.
pub fn escape(value: &str, style: Option<Quote>, close: bool) -> String {
    let (home, rest) = match value.strip_prefix("~/") {
        Some(rest) => ("~/", rest),
        None => ("", value),
    };
    match style {
        None => {
            let mut out = String::from(home);
            for (index, ch) in rest.char_indices() {
                let leading_only = ch == '~' || ch == '#' || ch == '=';
                if SPECIAL.contains(&ch) && (!leading_only || (index == 0 && home.is_empty())) {
                    out.push('\\');
                }
                out.push(ch);
            }
            out
        }
        Some(Quote::Single) if !rest.contains('\'') => {
            format!("{home}'{rest}{}", if close { "'" } else { "" })
        }
        Some(Quote::Single | Quote::Double) => {
            let mut out = format!("{home}\"");
            for ch in rest.chars() {
                if matches!(ch, '"' | '\\' | '$' | '`') {
                    out.push('\\');
                }
                out.push(ch);
            }
            if close {
                out.push('"');
            }
            out
        }
    }
}

/// Writes a value the way a shell reads it back, in the word's quoting style.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `value` - The value.
/// * `style` - The quote the word opened with, if any.
/// * `close` - Whether the word ends here; if not, a quote the user typed stays open.
///
/// # Returns
/// The shell text.
pub fn quote(kind: ShellKind, value: &str, style: Option<Quote>, close: bool) -> String {
    match kind {
        ShellKind::PowerShell | ShellKind::Cmd => windows::quote(kind, value, style, close),
        ShellKind::Zsh | ShellKind::Bash | ShellKind::Other => escape(value, style, close),
    }
}

/// Writes a suggested file or folder so that the shell reads it back as it is on disk.
///
/// # Arguments
/// * `scene` - The shell and the word as typed.
/// * `candidate` - The file or folder.
/// * `name` - Its path as the typed word names it.
/// * `style` - The quote the word opened with, if any.
///
/// # Returns
/// The shell text; a folder goes on with its separator.
fn path_insert(
    scene: &Scene<'_>,
    candidate: &Candidate,
    name: &str,
    style: Option<Quote>,
) -> String {
    let kind = scene.kind;
    let folder = candidate.kind == Kind::Folder;
    let separator = if folder { candidate.suffix } else { "" };
    let literal = |path: &str| match scene.wildcards {
        true => windows::without_wildcards(path),
        false => path.to_string(),
    };
    let quoted = |path: &str| match kind {
        ShellKind::PowerShell | ShellKind::Cmd => windows::quote_path(kind, path, style, !folder),
        _ => escape(path, style, !folder),
    };
    let word = match &candidate.written {
        Written::Raw(start) => {
            let last = name.rfind(['/', '\\']).map_or(0, |at| at + 1);
            let rest = literal(&name[last..]);
            match kind {
                ShellKind::Cmd => {
                    let rest = format!("{rest}{separator}");
                    windows::after_variable(kind, start, &rest, style, !folder)
                }
                ShellKind::PowerShell => {
                    windows::after_variable(kind, start, &rest, style, !folder) + separator
                }
                _ => {
                    let rest = escape(&rest, style.map(|_| Quote::Double), !folder);
                    let opening = usize::from(style.is_some());
                    format!("{start}{}{separator}", &rest[opening..])
                }
            }
        }
        Written::Path(path) if kind == ShellKind::Cmd => quoted(&format!("{path}{separator}")),
        Written::Path(path) => quoted(&literal(path)) + separator,
        Written::Typed => quoted(&literal(name)) + separator,
    };
    let word = match scene.target {
        Target::Untitled => windows::untitled(word),
        _ => word,
    };
    if !folder {
        return word + candidate.suffix;
    }
    let program = scene.target == Target::Program;
    if program && separator == "\\" && scene.sources.commands().loses_last_backslash() {
        let before = match &candidate.written {
            Written::Path(path) => path.clone(),
            Written::Raw(_) => scene.read(name).0.unwrap_or_default(),
            Written::Typed => String::new(),
        };
        if (before + name).contains(char::is_whitespace) {
            return word + separator;
        }
    }
    if kind == ShellKind::Cmd && !program {
        return windows::for_own_commands(word);
    }
    word
}

/// Tells whether a name matches the typed word.
///
/// # Arguments
/// * `name` - The candidate name.
/// * `query` - The typed word.
/// * `lower` - The typed word in lower case.
/// * `exact_case` - Whether case must match.
///
/// # Returns
/// `Some(true)` for a match with the same case, `Some(false)` for a case-insensitive one, `None` otherwise.
fn matches(name: &str, query: &str, lower: &str, exact_case: bool) -> Option<bool> {
    if name.starts_with(query) {
        return Some(true);
    }
    (!exact_case && continues(name, lower)).then_some(false)
}

type Ranking = (
    Reverse<bool>,
    Reverse<bool>,
    Reverse<u8>,
    Kind,
    usize,
    usize,
    String,
);

/// Filters, orders and trims the candidates, then builds their inserts.
///
/// # Arguments
/// * `scene` - The shell and the word as typed.
/// * `candidates` - Everything the context allows.
/// * `query` - The typed word.
/// * `style` - The word's quoting.
///
/// # Returns
/// At most [`MAX_ITEMS`] items, best first, without duplicate inserts.
fn rank(
    scene: &Scene<'_>,
    candidates: Vec<Candidate>,
    query: &str,
    style: Option<Quote>,
) -> Vec<Item> {
    let typed = !query.is_empty();
    let lower = query.to_lowercase();
    let mut scored: Vec<(Ranking, Candidate, String)> = candidates
        .into_iter()
        .filter_map(|candidate| {
            let (name, same_case) = candidate.names.iter().find_map(|name| {
                matches(name, query, &lower, candidate.exact_case).map(|case| (name.clone(), case))
            })?;
            let ranking = (
                Reverse(name == query),
                Reverse(same_case),
                Reverse(candidate.priority),
                candidate.kind,
                candidate.order,
                if typed { name.len() } else { 0 },
                name.to_lowercase(),
            );
            Some((ranking, candidate, name))
        })
        .collect();
    scored.sort_unstable_by(|left, right| left.0.cmp(&right.0).then_with(|| left.2.cmp(&right.2)));
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for (_, candidate, name) in scored {
        let (insert, caret) = match &candidate.insert {
            Some(value) => match value.find(CURSOR_MARK) {
                Some(at) => (value.replacen(CURSOR_MARK, "", 1), Some(at)),
                None => (value.clone(), None),
            },
            None if matches!(candidate.kind, Kind::File | Kind::Folder) => {
                (path_insert(scene, &candidate, &name, style), None)
            }
            None => {
                let word = quote(scene.kind, &name, style, true);
                (format!("{word}{}", candidate.suffix), None)
            }
        };
        if !seen.insert(insert.clone()) {
            continue;
        }
        let label = candidate.label.unwrap_or(name);
        items.push(Item {
            kind: candidate.kind,
            label,
            detail: candidate.detail,
            insert,
            caret,
        });
        if items.len() == MAX_ITEMS {
            break;
        }
    }
    items
}
