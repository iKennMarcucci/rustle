use std::collections::HashMap;

use rustle_core::repeats::{put_size, take_size};

use super::{Arg, Generator, Opt, Spec, Suggestion, Templates};

const MAX_DEPTH: usize = 64;
const TEXT_END: char = '\u{1f}';
const NO_TEXT: usize = 0;
const NEXT_TEXT: usize = 1;
const EARLIER_TEXT: usize = 2;

const SPEC_HIDDEN: u8 = 1;
const SPEC_POSIX: u8 = 2;
const SPEC_OPTIONS_FIRST: u8 = 4;
const OPT_PERSISTENT: u8 = 1;
const OPT_REPEATABLE: u8 = 2;
const OPT_REQUIRED: u8 = 4;
const OPT_HIDDEN: u8 = 8;
const ARG_OPTIONAL: u8 = 1;
const ARG_VARIADIC: u8 = 2;
const ARG_COMMAND: u8 = 4;
const ARG_OPTIONS_BREAK: u8 = 8;
const TEMPLATE_FILES: u8 = 1;
const TEMPLATE_FOLDERS: u8 = 2;
const TEMPLATE_HISTORY: u8 = 4;
const GENERATOR_POST: u8 = 8;

/// Packs boolean fields into one byte.
///
/// # Arguments
/// * `bits` - Pairs of flag value and whether it is set.
///
/// # Returns
/// The byte.
fn flags(bits: &[(u8, bool)]) -> u8 {
    bits.iter()
        .filter(|(_, set)| *set)
        .fold(0, |byte, (bit, _)| byte | bit)
}

/// Packs templates into flag bits.
///
/// # Arguments
/// * `templates` - The templates.
///
/// # Returns
/// The bits.
fn template_bits(templates: Templates) -> u8 {
    flags(&[
        (TEMPLATE_FILES, templates.files),
        (TEMPLATE_FOLDERS, templates.folders),
        (TEMPLATE_HISTORY, templates.history),
    ])
}

/// Unpacks templates from flag bits.
///
/// # Arguments
/// * `byte` - The bits.
///
/// # Returns
/// The templates.
fn templates_from(byte: u8) -> Templates {
    Templates {
        files: byte & TEMPLATE_FILES != 0,
        folders: byte & TEMPLATE_FOLDERS != 0,
        history: byte & TEMPLATE_HISTORY != 0,
    }
}

#[derive(Default)]
pub struct Writer {
    strings: Vec<String>,
    lookup: HashMap<String, usize>,
    body: Vec<u8>,
}

impl Writer {
    /// Encodes one spec tree with its own string table.
    ///
    /// # Arguments
    /// * `spec` - The root spec.
    ///
    /// # Returns
    /// The string table followed by the tree.
    pub fn chunk(spec: &Spec) -> Vec<u8> {
        let mut writer = Self::default();
        writer.spec(spec);
        let mut table = String::new();
        for text in &writer.strings {
            table.push_str(&text.replace(TEXT_END, " "));
            table.push(TEXT_END);
        }
        let mut out = Vec::new();
        put_size(&mut out, table.len());
        out.extend_from_slice(table.as_bytes());
        out.extend_from_slice(&writer.body);
        out
    }

    /// Writes a number into the tree.
    ///
    /// # Arguments
    /// * `value` - The number.
    fn number(&mut self, value: usize) {
        put_size(&mut self.body, value);
    }

    /// Writes a string as the next one of the table or as a reference to an earlier one.
    ///
    /// # Arguments
    /// * `text` - The string.
    fn text(&mut self, text: &str) {
        let known = self.lookup.get(text).copied();
        self.number(known.map_or(NEXT_TEXT, |index| index + EARLIER_TEXT));
        if known.is_none() {
            self.lookup.insert(text.to_string(), self.strings.len());
            self.strings.push(text.to_string());
        }
    }

    /// Writes an optional string.
    ///
    /// # Arguments
    /// * `text` - The string, if any.
    fn maybe(&mut self, text: Option<&str>) {
        match text {
            Some(text) => self.text(text),
            None => self.number(NO_TEXT),
        }
    }

    /// Writes a list of strings.
    ///
    /// # Arguments
    /// * `texts` - The strings.
    fn texts(&mut self, texts: &[String]) {
        self.number(texts.len());
        for text in texts {
            self.text(text);
        }
    }

    /// Writes an optional priority as 0 or the value plus one.
    ///
    /// # Arguments
    /// * `priority` - The priority, if any.
    fn priority(&mut self, priority: Option<u8>) {
        self.number(priority.map_or(0, |value| usize::from(value) + 1));
    }

    /// Writes a command or subcommand.
    ///
    /// # Arguments
    /// * `spec` - The command.
    fn spec(&mut self, spec: &Spec) {
        self.texts(&spec.names);
        self.maybe(spec.description.as_deref());
        self.body.push(flags(&[
            (SPEC_HIDDEN, spec.hidden),
            (SPEC_POSIX, spec.posix_noncompliant),
            (SPEC_OPTIONS_FIRST, spec.options_first),
        ]));
        self.priority(spec.priority);
        self.maybe(spec.insert.as_deref());
        self.maybe(spec.load.as_deref());
        self.number(spec.options.len());
        for option in &spec.options {
            self.option(option);
        }
        self.args(&spec.args);
        self.suggestions(&spec.additional);
        self.number(spec.subcommands.len());
        for sub in &spec.subcommands {
            self.spec(sub);
        }
    }

    /// Writes an option.
    ///
    /// # Arguments
    /// * `option` - The option.
    fn option(&mut self, option: &Opt) {
        self.texts(&option.names);
        self.maybe(option.description.as_deref());
        self.body.push(flags(&[
            (OPT_PERSISTENT, option.persistent),
            (OPT_REPEATABLE, option.repeatable),
            (OPT_REQUIRED, option.required),
            (OPT_HIDDEN, option.hidden),
        ]));
        self.maybe(option.separator.as_deref());
        self.priority(option.priority);
        self.maybe(option.insert.as_deref());
        self.args(&option.args);
    }

    /// Writes a list of arguments.
    ///
    /// # Arguments
    /// * `args` - The arguments.
    fn args(&mut self, args: &[Arg]) {
        self.number(args.len());
        for arg in args {
            self.maybe(arg.name.as_deref());
            self.maybe(arg.description.as_deref());
            self.body.push(
                flags(&[
                    (ARG_OPTIONAL, arg.optional),
                    (ARG_VARIADIC, arg.variadic),
                    (ARG_COMMAND, arg.command),
                    (ARG_OPTIONS_BREAK, arg.options_break),
                ]) | (template_bits(arg.templates) << 4),
            );
            self.maybe(arg.load.as_deref());
            self.suggestions(&arg.suggestions);
            self.number(arg.generators.len());
            for generator in &arg.generators {
                self.generator(generator);
            }
        }
    }

    /// Writes a generator's static parts.
    ///
    /// # Arguments
    /// * `generator` - The generator.
    fn generator(&mut self, generator: &Generator) {
        self.texts(&generator.script);
        self.maybe(generator.split.as_deref());
        self.body.push(
            template_bits(generator.templates) | if generator.post { GENERATOR_POST } else { 0 },
        );
    }

    /// Writes a list of static suggestions.
    ///
    /// # Arguments
    /// * `suggestions` - The suggestions.
    fn suggestions(&mut self, suggestions: &[Suggestion]) {
        self.number(suggestions.len());
        for suggestion in suggestions {
            self.texts(&suggestion.names);
            self.maybe(suggestion.description.as_deref());
            self.maybe(suggestion.insert.as_deref());
            self.priority(suggestion.priority);
            self.body.push(u8::from(suggestion.hidden));
        }
    }
}

pub struct Reader<'a> {
    rest: &'a [u8],
    strings: Vec<&'a str>,
    next: usize,
}

impl<'a> Reader<'a> {
    /// Starts reading raw bytes without a string table.
    ///
    /// # Arguments
    /// * `bytes` - The data.
    ///
    /// # Returns
    /// The reader at the first byte.
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            rest: bytes,
            strings: Vec::new(),
            next: 0,
        }
    }

    /// Decodes a chunk written by [`Writer::chunk`].
    ///
    /// # Arguments
    /// * `bytes` - The decompressed chunk.
    ///
    /// # Returns
    /// The spec tree, or `None` when the data is damaged.
    pub fn chunk(bytes: &'a [u8]) -> Option<Spec> {
        let mut reader = Self::new(bytes);
        let len = reader.count()?;
        let table = std::str::from_utf8(reader.take(len)?).ok()?;
        reader.strings = table.split_terminator(TEXT_END).collect();
        let spec = reader.spec(0)?;
        reader.rest.is_empty().then_some(spec)
    }

    /// Returns what was not read yet.
    ///
    /// # Returns
    /// The bytes.
    pub fn rest(&self) -> &'a [u8] {
        self.rest
    }

    /// Takes some bytes.
    ///
    /// # Arguments
    /// * `len` - How many.
    ///
    /// # Returns
    /// The bytes, or `None` past the end.
    pub fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.rest.split_at_checked(len)?;
        self.rest = rest;
        Some(taken)
    }

    /// Reads one byte.
    ///
    /// # Returns
    /// The byte, or `None` past the end.
    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    /// Reads a size or an index.
    ///
    /// # Returns
    /// The number, or `None` when it is damaged.
    pub fn number(&mut self) -> Option<usize> {
        take_size(&mut self.rest)
    }

    /// Reads a count that cannot exceed the bytes left, so damaged data never allocates much.
    ///
    /// # Returns
    /// The count, or `None` when it is impossible.
    pub fn count(&mut self) -> Option<usize> {
        self.number().filter(|count| *count <= self.rest.len())
    }

    /// Reads a string.
    ///
    /// # Returns
    /// The string, or `None` when there is none.
    fn text(&mut self) -> Option<String> {
        self.maybe()?
    }

    /// Reads an optional string.
    ///
    /// # Returns
    /// `Some(None)` for no string, `None` for a bad reference.
    fn maybe(&mut self) -> Option<Option<String>> {
        let index = match self.number()? {
            NO_TEXT => return Some(None),
            NEXT_TEXT => {
                self.next += 1;
                self.next - 1
            }
            earlier => earlier - EARLIER_TEXT,
        };
        self.strings
            .get(index)
            .map(|text| Some((*text).to_string()))
    }

    /// Reads a list of string references.
    ///
    /// # Returns
    /// The strings, or `None` when damaged.
    fn texts(&mut self) -> Option<Vec<String>> {
        let count = self.count()?;
        (0..count).map(|_| self.text()).collect()
    }

    /// Reads an optional priority.
    ///
    /// # Returns
    /// `Some(None)` for none, `None` when out of range.
    fn priority(&mut self) -> Option<Option<u8>> {
        match self.number()? {
            0 => Some(None),
            value => u8::try_from(value - 1).ok().map(Some),
        }
    }

    /// Reads a command or subcommand.
    ///
    /// # Arguments
    /// * `depth` - How deep in the tree it is, bounded so damaged data cannot recurse forever.
    ///
    /// # Returns
    /// The command, or `None` when damaged.
    fn spec(&mut self, depth: usize) -> Option<Spec> {
        if depth > MAX_DEPTH {
            return None;
        }
        let names = self.texts()?;
        let description = self.maybe()?;
        let bits = self.byte()?;
        let priority = self.priority()?;
        let insert = self.maybe()?;
        let load = self.maybe()?;
        let count = self.count()?;
        let options = (0..count)
            .map(|_| self.option())
            .collect::<Option<Vec<_>>>()?;
        let args = self.args()?;
        let additional = self.suggestions()?;
        let count = self.count()?;
        let subcommands = (0..count)
            .map(|_| self.spec(depth + 1))
            .collect::<Option<Vec<_>>>()?;
        Some(Spec {
            names,
            description,
            subcommands,
            options,
            args,
            load,
            hidden: bits & SPEC_HIDDEN != 0,
            posix_noncompliant: bits & SPEC_POSIX != 0,
            options_first: bits & SPEC_OPTIONS_FIRST != 0,
            priority,
            insert,
            additional,
        })
    }

    /// Reads an option.
    ///
    /// # Returns
    /// The option, or `None` when damaged.
    fn option(&mut self) -> Option<Opt> {
        let names = self.texts()?;
        let description = self.maybe()?;
        let bits = self.byte()?;
        let separator = self.maybe()?;
        let priority = self.priority()?;
        let insert = self.maybe()?;
        let args = self.args()?;
        Some(Opt {
            names,
            description,
            args,
            persistent: bits & OPT_PERSISTENT != 0,
            repeatable: bits & OPT_REPEATABLE != 0,
            required: bits & OPT_REQUIRED != 0,
            hidden: bits & OPT_HIDDEN != 0,
            separator,
            priority,
            insert,
        })
    }

    /// Reads a list of arguments.
    ///
    /// # Returns
    /// The arguments, or `None` when damaged.
    fn args(&mut self) -> Option<Vec<Arg>> {
        let count = self.count()?;
        (0..count)
            .map(|_| {
                let name = self.maybe()?;
                let description = self.maybe()?;
                let bits = self.byte()?;
                let load = self.maybe()?;
                let suggestions = self.suggestions()?;
                let count = self.count()?;
                let generators = (0..count)
                    .map(|_| self.generator())
                    .collect::<Option<Vec<_>>>()?;
                Some(Arg {
                    name,
                    description,
                    optional: bits & ARG_OPTIONAL != 0,
                    variadic: bits & ARG_VARIADIC != 0,
                    command: bits & ARG_COMMAND != 0,
                    options_break: bits & ARG_OPTIONS_BREAK != 0,
                    load,
                    templates: templates_from(bits >> 4),
                    suggestions,
                    generators,
                })
            })
            .collect()
    }

    /// Reads a generator.
    ///
    /// # Returns
    /// The generator, or `None` when damaged.
    fn generator(&mut self) -> Option<Generator> {
        let script = self.texts()?;
        let split = self.maybe()?;
        let bits = self.byte()?;
        Some(Generator {
            script,
            split,
            templates: templates_from(bits),
            post: bits & GENERATOR_POST != 0,
        })
    }

    /// Reads a list of static suggestions.
    ///
    /// # Returns
    /// The suggestions, or `None` when damaged.
    fn suggestions(&mut self) -> Option<Vec<Suggestion>> {
        let count = self.count()?;
        (0..count)
            .map(|_| {
                let names = self.texts()?;
                let description = self.maybe()?;
                let insert = self.maybe()?;
                let priority = self.priority()?;
                let hidden = self.byte()? != 0;
                Some(Suggestion {
                    names,
                    description,
                    insert,
                    priority,
                    hidden,
                })
            })
            .collect()
    }
}
