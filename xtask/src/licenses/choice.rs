use super::crates::Crate;

const APACHE: &str = "Apache-2.0";
const HOLDERS: &str = "<holders>";
const STANDARD_COST: usize = 100;

const KNOWN: [(&str, &str); 14] = [
    (
        "MIT",
        "included in all copies or substantial portions of the software",
    ),
    (
        APACHE,
        "terms and conditions for use, reproduction, and distribution",
    ),
    (
        "BSD-3-Clause",
        "endorse or promote products derived from this software",
    ),
    (
        "BSD-2-Clause",
        "materials provided with the distribution. this software is provided",
    ),
    (
        "ISC",
        "provided that the above copyright notice and this permission notice appear in all copies",
    ),
    (
        "Zlib",
        "altered source versions must be plainly marked as such",
    ),
    ("Unicode-3.0", "unicode license v3"),
    ("BSL-1.0", "boost software license - version 1.0"),
    (
        "0BSD",
        "for any purpose with or without fee is hereby granted. the software",
    ),
    (
        "MIT-0",
        "and to permit persons to whom the software is furnished to do so. the software",
    ),
    ("CC0-1.0", "cc0 1.0 universal"),
    (
        "Unlicense",
        "this is free and unencumbered software released into the public domain",
    ),
    (
        "Apache-2.0 WITH LLVM-exception",
        "llvm exceptions to the apache 2.0 license",
    ),
    ("MPL-2.0", "mozilla public license version 2.0"),
];

const STANDARD: [(&str, &str); 6] = [
    (APACHE, include_str!("../../../LICENSE-APACHE")),
    ("MIT", include_str!("standard/MIT.txt")),
    ("BSD-3-Clause", include_str!("standard/BSD-3-Clause.txt")),
    ("BSD-2-Clause", include_str!("standard/BSD-2-Clause.txt")),
    ("ISC", include_str!("standard/ISC.txt")),
    ("Zlib", include_str!("standard/Zlib.txt")),
];

pub struct Paper {
    pub text: String,
    pub is_notice: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Choice {
    pub licenses: Vec<String>,
    pub without_file: Vec<String>,
    pub texts: Vec<String>,
}

/// Chooses the licence a crate is used under and gathers the texts that go with it.
///
/// # Arguments
/// * `package` - The crate.
///
/// # Returns
/// The choice, or `None` when no licence on offer is known and has a text.
pub fn choose(package: &Crate) -> Option<Choice> {
    let papers: Vec<_> = package
        .papers
        .iter()
        .map(|paper| (paper, carried(&paper.text)))
        .collect();
    let is_carried = |license: &str| papers.iter().any(|(_, found)| found.contains(&license));
    let total = |licenses: &Vec<String>| {
        let costs = licenses.iter().map(|name| cost(name, is_carried(name)));
        costs.sum::<Option<usize>>()
    };
    let offered = alternatives(&package.offers)?;
    let licenses = offered
        .iter()
        .filter(|licenses| total(licenses).is_some())
        .min_by_key(|licenses| total(licenses))?
        .clone();
    let without_file: Vec<String> = licenses
        .iter()
        .filter(|name| !is_carried(name))
        .cloned()
        .collect();
    let is_left_aside = |license: &&str| {
        let names = |licenses: &[String]| licenses.iter().any(|name| name == license);
        !names(&licenses) && offered.iter().any(|choice| names(choice))
    };
    let belongs = |paper: &Paper, found: &[&str]| {
        paper.is_notice || found.is_empty() || !found.iter().all(is_left_aside)
    };
    let standard = without_file
        .iter()
        .filter_map(|name| standard_text(name, package));
    let texts = papers
        .iter()
        .filter(|(paper, found)| belongs(paper, found))
        .map(|(paper, _)| paper.text.clone())
        .chain(standard)
        .collect();
    Some(Choice {
        licenses,
        without_file,
        texts,
    })
}

/// Ranks a licence, the ones whose own text a crate brings before the standard texts.
///
/// # Arguments
/// * `license` - The licence.
/// * `is_carried` - Whether a file of the crate holds its text.
///
/// # Returns
/// A lower number for a better choice, or `None` when there is no text or Rustle does not know the licence.
fn cost(license: &str, is_carried: bool) -> Option<usize> {
    if is_carried {
        KNOWN.iter().position(|(known, _)| *known == license)
    } else {
        let place = STANDARD.iter().position(|(known, _)| *known == license)?;
        Some(STANDARD_COST + place)
    }
}

/// Names the licences whose text is in a file.
///
/// # Arguments
/// * `text` - The file's text.
///
/// # Returns
/// The licences.
fn carried(text: &str) -> Vec<&'static str> {
    let text = one_line(text).to_lowercase();
    KNOWN
        .into_iter()
        .filter(|(_, mark)| text.contains(mark))
        .map(|(license, _)| license)
        .collect()
}

/// Joins the words of a text, so that equal texts are equal however their lines are broken.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The words with one space between them.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Writes the standard text of a licence for a crate that brings none.
///
/// # Arguments
/// * `license` - The licence.
/// * `package` - The crate, whose authors are named as the holders.
///
/// # Returns
/// The text, or `None` when there is no standard text.
fn standard_text(license: &str, package: &Crate) -> Option<String> {
    let (_, text) = STANDARD.iter().find(|(known, _)| *known == license)?;
    let holders = if package.authors.is_empty() {
        format!("the authors of {}", package.id.name)
    } else {
        package.authors.join(", ")
    };
    Some(text.replace(HOLDERS, &holders))
}

/// Reads a licence expression into the sets of licences it lets one choose from.
///
/// # Arguments
/// * `expression` - The expression, also with the old `/` for `OR`.
///
/// # Returns
/// One set per choice, or `None` when it is not an expression.
fn alternatives(expression: &str) -> Option<Vec<Vec<String>>> {
    let spaced = expression
        .replace('/', " OR ")
        .replace('(', " ( ")
        .replace(')', " ) ");
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let (choices, rest) = any_of(&words)?;
    rest.is_empty().then_some(choices)
}

type Parsed<'a> = Option<(Vec<Vec<String>>, &'a [&'a str])>;

/// Reads parts joined by `OR`.
///
/// # Arguments
/// * `words` - The words left.
///
/// # Returns
/// The choices and the words after them.
fn any_of<'a>(words: &'a [&'a str]) -> Parsed<'a> {
    let (mut choices, mut rest) = all_of(words)?;
    while let Some(("OR", after)) = first(rest) {
        let (more, left) = all_of(after)?;
        choices.extend(more);
        rest = left;
    }
    Some((choices, rest))
}

/// Reads parts joined by `AND`.
///
/// # Arguments
/// * `words` - The words left.
///
/// # Returns
/// The choices and the words after them.
fn all_of<'a>(words: &'a [&'a str]) -> Parsed<'a> {
    let (mut choices, mut rest) = one(words)?;
    while let Some(("AND", after)) = first(rest) {
        let (more, left) = one(after)?;
        choices = choices
            .iter()
            .flat_map(|these| more.iter().map(|those| [&these[..], &those[..]].concat()))
            .collect();
        rest = left;
    }
    Some((choices, rest))
}

/// Reads a licence, with its exception if it has one, or an expression in brackets.
///
/// # Arguments
/// * `words` - The words left.
///
/// # Returns
/// The choices and the words after them.
fn one<'a>(words: &'a [&'a str]) -> Parsed<'a> {
    match words {
        ["(", inside @ ..] => match any_of(inside)? {
            (choices, [")", rest @ ..]) => Some((choices, rest)),
            _ => None,
        },
        [")" | "OR" | "AND" | "WITH", ..] | [] => None,
        [license, "WITH", exception, rest @ ..] => {
            Some((vec![vec![format!("{license} WITH {exception}")]], rest))
        }
        [license, rest @ ..] => Some((vec![vec![license.to_string()]], rest)),
    }
}

/// Splits the first word off.
///
/// # Arguments
/// * `words` - The words.
///
/// # Returns
/// It and the others, or `None` when there is none.
fn first<'a>(words: &'a [&'a str]) -> Option<(&'a str, &'a [&'a str])> {
    words.split_first().map(|(word, rest)| (*word, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::licenses::crates::Id;

    const MIT: &str = include_str!("standard/MIT.txt");
    const UNLICENSE: &str =
        "This is free and unencumbered software\nreleased into the public domain.";

    fn package(offers: &str, papers: &[(&str, bool)]) -> Crate {
        Crate {
            id: Id {
                name: "x".to_string(),
                version: "1.0.0".to_string(),
            },
            offers: offers.to_string(),
            authors: vec!["Ana".to_string(), "Luis".to_string()],
            papers: papers
                .iter()
                .map(|(text, is_notice)| Paper {
                    text: text.to_string(),
                    is_notice: *is_notice,
                })
                .collect(),
        }
    }

    fn chosen(offers: &str, papers: &[(&str, bool)]) -> (String, String, usize) {
        let choice = choose(&package(offers, papers)).unwrap();
        (
            choice.licenses.join(" AND "),
            choice.without_file.join(" AND "),
            choice.texts.len(),
        )
    }

    fn answer(licenses: &str, without_file: &str, texts: usize) -> (String, String, usize) {
        (licenses.to_string(), without_file.to_string(), texts)
    }

    #[test]
    fn an_expression_gives_every_choice() {
        for (expression, expected) in [
            ("MIT", "MIT"),
            ("MIT/Apache-2.0", "MIT|Apache-2.0"),
            ("MIT / Apache-2.0", "MIT|Apache-2.0"),
            (
                "(MIT OR Apache-2.0) AND Unicode-3.0",
                "MIT+Unicode-3.0|Apache-2.0+Unicode-3.0",
            ),
            ("A OR B AND C", "A|B+C"),
            (
                "Apache-2.0 WITH LLVM-exception OR MIT",
                "Apache-2.0 WITH LLVM-exception|MIT",
            ),
        ] {
            let read = alternatives(expression).unwrap();
            let read: Vec<String> = read.iter().map(|all| all.join("+")).collect();
            assert_eq!(read.join("|"), expected, "{expression}");
        }
        for wrong in ["", "MIT OR", "(MIT", "MIT)", "MIT Apache-2.0", "AND MIT"] {
            assert_eq!(alternatives(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn each_standard_text_is_known_as_its_licence() {
        for (license, text) in STANDARD {
            assert_eq!(carried(text), [license]);
        }
    }

    #[test]
    fn the_text_a_crate_brings_wins_over_a_standard_one() {
        let apache = STANDARD[0].1;
        assert_eq!(
            chosen("Unlicense OR MIT", &[(UNLICENSE, false), (MIT, false)]),
            answer("MIT", "", 1)
        );
        assert_eq!(
            chosen("MIT OR Apache-2.0", &[(apache, false)]),
            answer(APACHE, "", 1)
        );
        assert_eq!(chosen("MIT OR Apache-2.0", &[]), answer(APACHE, APACHE, 1));
        assert_eq!(
            chosen("Unlicense", &[(UNLICENSE, false)]),
            answer("Unlicense", "", 1)
        );
    }

    #[test]
    fn notices_and_files_nobody_knows_are_kept() {
        let apache = STANDARD[0].1;
        let papers = [(MIT, false), (apache, true), ("Other terms", false)];
        assert_eq!(chosen("MIT", &papers), answer("MIT", "", 3));
        assert_eq!(chosen("MIT", &papers[2..]), answer("MIT", "MIT", 2));
    }

    #[test]
    fn a_licence_the_crate_does_not_offer_is_kept_with_its_text() {
        let apache = STANDARD[0].1;
        let (three, two) = (STANDARD[2].1, STANDARD[3].1);
        let both = format!("{apache}\n{three}");
        for (offers, papers, texts) in [
            ("MIT", &[(MIT, false), (three, false)][..], 2),
            ("MIT OR Apache-2.0", &[(MIT, false), (&both, false)], 2),
            ("MIT OR BSD-2-Clause", &[(MIT, false), (three, false)], 2),
            ("MIT OR BSD-2-Clause", &[(MIT, false), (two, false)], 1),
            ("MIT OR BSD-3-Clause", &[(MIT, false), (three, false)], 1),
            ("MIT OR Apache-2.0", &[(MIT, false), (apache, false)], 1),
        ] {
            assert_eq!(chosen(offers, papers), answer("MIT", "", texts), "{offers}");
        }
    }

    #[test]
    fn a_standard_text_names_the_authors() {
        let choice = choose(&package("MIT", &[])).unwrap();
        assert!(choice.texts[0].contains("Copyright (c) Ana, Luis\n"));
        let mut nameless = package("MIT", &[]);
        nameless.authors.clear();
        let choice = choose(&nameless).unwrap();
        assert!(choice.texts[0].contains("Copyright (c) the authors of x\n"));
    }

    #[test]
    fn a_licence_nobody_looked_at_is_not_chosen() {
        for (offers, papers) in [
            ("", &[(MIT, false)][..]),
            ("GPL-3.0-only", &[("GNU GENERAL PUBLIC LICENSE", false)]),
            ("MIT AND GPL-3.0-only", &[(MIT, false)]),
            ("Unicode-3.0", &[]),
        ] {
            assert_eq!(choose(&package(offers, papers)), None, "{offers}");
        }
    }
}
