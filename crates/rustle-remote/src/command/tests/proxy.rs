use super::*;

fn percent_expand(text: &str, host: &str, port: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character != '%' {
            out.push(character);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some('h') => out.push_str(host),
            Some('p') => out.push_str(port),
            other => panic!("unknown token %{other:?} in {text}"),
        }
    }
    out
}

fn resolved(words: &[Word], host: &str, port: &str) -> Vec<String> {
    words
        .iter()
        .map(|word| match word {
            Word::Literal(text) => text.clone(),
            Word::Tokens(text) => percent_expand(text, host, port),
        })
        .collect()
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn hostile_path(platform: Platform, roots: [&str; 2], rng: &mut Rng) -> String {
    const ALPHABET: &[&str] = &[
        "a", "Z", "0", " ", "'", "\"", "$", "`", "\\", "%", "%h", "%%", ";", "&", "|", "*", "?",
        "!", "(", ")", "{", "}", "#", "~", "é", "<", ">", "\t", "=", "-", "/",
    ];
    loop {
        let length = 1 + rng.below(12);
        let tail: String = (0..length)
            .map(|_| ALPHABET[rng.below(ALPHABET.len())])
            .collect();
        let path = format!("{}{tail}", roots[rng.below(2)]);
        if crate::model::identity_problem(platform, &path).is_none() {
            return path;
        }
    }
}

/// Checks that what ssh runs for random chains of hosts splits back into the words that were meant.
///
/// # Arguments
/// * `options` - The system, its ssh and the home folder.
/// * `config` - A hostile path of a config file.
/// * `roots` - What the paths of key files start with.
/// * `split` - Splits a command line as that system does.
pub fn check(
    options: &CommandOptions<'_>,
    config: &str,
    roots: [&str; 2],
    split: fn(&str) -> Vec<String>,
) {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for case in 0..60 {
        let depth = 1 + rng.below(4);
        let mut hosts: Vec<Host> = Vec::new();
        for index in 0..=depth {
            let byte = u8::try_from(index + 1).unwrap();
            let address = ["bastion.example", "10.1.2.3", "fe80::1%en0", "jump_01"][rng.below(4)];
            let mut item = host(byte, address);
            item.auth = Auth::Key;
            item.identity = hostile_path(options.platform, roots, &mut rng);
            if rng.below(2) == 0 {
                item.user = ["ana", "svc.deploy", "j-doe"][rng.below(3)].into();
            }
            if rng.below(2) == 0 {
                item.port = Some(u16::try_from(1 + rng.below(65534)).unwrap());
            }
            if index > 0 {
                item.jump = Some(hosts[index - 1].uid);
            }
            hosts.push(item);
        }
        let target = hosts.pop().unwrap();
        let all = hosts.clone();
        let mut hops: Vec<&Host> = chain(&target, &all).unwrap();
        assert_eq!(hops.len(), depth);
        let options = CommandOptions {
            config_file: (case % 3 == 0).then_some(config),
            ..*options
        };
        let mut reached = target.clone();
        while !hops.is_empty() {
            let words = proxy_words(&hops, &options).unwrap();
            let port = reached.port.unwrap_or(22).to_string();
            let expanded =
                percent_expand(&render(options.platform, &words), &reached.address, &port);
            let split = split(&expanded);
            assert_eq!(
                split,
                resolved(&words, &reached.address, &port),
                "case {case}"
            );
            let hop = *hops.last().unwrap();
            let identity_at = split.iter().position(|word| word == "-i").unwrap();
            assert_eq!(
                percent_expand(&split[identity_at + 1], "x", "1"),
                hop.identity_path(options.platform, options.home),
                "case {case}"
            );
            assert_eq!(split.last(), Some(&hop.address));
            assert_eq!(split[split.len() - 2], "--");
            reached = hop.clone();
            hops.pop();
        }
    }
}
