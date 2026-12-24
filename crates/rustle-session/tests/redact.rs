#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use rustle_session::Redactor;

fn hidden(text: &str) -> String {
    Redactor::default().text(text)
}

#[test]
fn provider_tokens_are_hidden_only_as_whole_words() {
    let aws = "id AKIAIOSFODNN7EXAMPLE end";
    assert_eq!(hidden(aws), format!("id {} end", "*".repeat(20)));
    for kept in [
        "xAKIAIOSFODNN7EXAMPLE",
        "AKIAIOSFODNN7EXAMPLEX",
        "AKIAiosfodnn7example",
    ] {
        assert_eq!(hidden(kept), kept);
    }
    let github = format!("ghp_{}", "a1B2".repeat(9));
    assert_eq!(
        hidden(&format!("t={github};")),
        format!("t={};", "*".repeat(40))
    );
    let pat = format!("github_pat_{}", "Ab_1".repeat(8));
    assert_eq!(hidden(&pat), "*".repeat(pat.len()));
    assert_eq!(hidden("ghp_short"), "ghp_short");
    let slack = "xoxb-1234567890-abcdefghij";
    assert_eq!(hidden(slack), "*".repeat(slack.len()));
}

#[test]
fn jwts_bearer_tokens_and_url_passwords_are_hidden() {
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl";
    assert_eq!(
        hidden(&format!("jwt {jwt}")),
        format!("jwt {}", "*".repeat(jwt.len()))
    );
    assert_eq!(hidden("eyJabc.notjwt.x"), "eyJabc.notjwt.x");
    assert_eq!(
        hidden("Authorization: Bearer abcdefgh12345"),
        "Authorization: Bearer *************"
    );
    assert_eq!(hidden("bearer short"), "bearer short");
    assert_eq!(
        hidden("psql postgres://admin:hunter2@db.local:5432/app"),
        "psql postgres://admin:*******@db.local:5432/app"
    );
    assert_eq!(
        hidden("open https://example.com:8080/x@y"),
        "open https://example.com:8080/x@y"
    );
}

#[test]
fn values_of_secret_looking_keys_are_hidden() {
    let cases = [
        ("export GITHUB_TOKEN=abc123", "export GITHUB_TOKEN=******"),
        ("DB_PASSWORD='p a s s' next", "DB_PASSWORD='*******' next"),
        (
            r#"{"password": "x1", "user": "kenn"}"#,
            r#"{"password": "**", "user": "kenn"}"#,
        ),
        ("tool --password=foo -v", "tool --password=*** -v"),
        ("api_key: k1", "api_key: **"),
        ("apiKey=k2", "apiKey=**"),
        ("url?token=abc&page=2", "url?token=***&page=2"),
        ("password=ñandú end", "password=***** end"),
        ("max_tokens=100", "max_tokens=100"),
        ("Password:", "Password:"),
        ("TOKEN=$SECRET_VALUE", "TOKEN=$SECRET_VALUE"),
        ("if [ $token == x ]", "if [ $token == x ]"),
        ("token != other", "token != other"),
        ("ls -la", "ls -la"),
    ];
    for (input, expected) in cases {
        assert_eq!(hidden(input), expected, "{input}");
    }
}

#[test]
fn secrets_given_as_the_next_word_are_hidden() {
    let cases = [
        (
            "mysql --password hunter2 -u root",
            "mysql --password ******* -u root",
        ),
        (
            "tool --password 'p a s s' next",
            "tool --password '*******' next",
        ),
        (
            "gh auth login --with-token abc",
            "gh auth login --with-token ***",
        ),
        ("curl --api-key k1 x", "curl --api-key ** x"),
        ("az login --client-secret s1", "az login --client-secret **"),
        ("  --password hunter2 \\", "  --password ******* \\"),
        (
            "Connect-It -Password hunter2",
            "Connect-It -Password *******",
        ),
        (
            "Connect-It -Token \"ab cd\" -Force",
            "Connect-It -Token \"*****\" -Force",
        ),
        (
            "Connect-It -AccessToken abc; ls",
            "Connect-It -AccessToken ***; ls",
        ),
        ("Connect-It -Password:abc", "Connect-It -Password:***"),
        ("$env:TOKEN = 'abc'", "$env:TOKEN = '***'"),
        ("set DB_PASSWORD=abc & run", "set DB_PASSWORD=*** & run"),
        ("set \"API_TOKEN=abc\"", "set \"API_TOKEN=***\""),
        ("  -x --password abc  \\", "  -x --password ***  \\"),
        (
            "-Password (ConvertTo-SecureString 'abc' -AsPlainText -Force)",
            "-Password (ConvertTo-SecureString '***' -AsPlainText -Force)",
        ),
        (
            "ConvertTo-SecureString -String \"abc\" -AsPlainText",
            "ConvertTo-SecureString -String \"***\" -AsPlainText",
        ),
        (
            "cmd /c \"mysql --password abc\"",
            "cmd /c \"mysql --password ***\"",
        ),
        ("--password ñandú end", "--password ***** end"),
    ];
    for (input, expected) in cases {
        assert_eq!(hidden(input), expected, "{input}");
    }
}

#[test]
fn the_text_of_a_secure_string_is_hidden_in_any_order() {
    let cases = [
        (
            "ConvertTo-SecureString -AsPlainText -Force -String hunter2",
            "ConvertTo-SecureString -AsPlainText -Force -String *******",
        ),
        (
            "ConvertTo-SecureString -AsPlainText hunter2 -Force",
            "ConvertTo-SecureString -AsPlainText ******* -Force",
        ),
        (
            "ConvertTo-SecureString -AsPlainText -Force 'hunter 2'",
            "ConvertTo-SecureString -AsPlainText -Force '********'",
        ),
        (
            "ConvertTo-SecureString -Key $k -String hunter2",
            "ConvertTo-SecureString -Key $k -String *******",
        ),
        (
            "ConvertTo-SecureString -Key (1..16 | % { $_ }) hunter2",
            "ConvertTo-SecureString -Key (1..16 | % { $_ }) *******",
        ),
        (
            "ConvertTo-SecureString -k 1, 2, 3 hunter2",
            "ConvertTo-SecureString -k 1, 2, 3 *******",
        ),
        (
            "ConvertTo-SecureString -SecureKey:$k hunter2",
            "ConvertTo-SecureString -SecureKey:$k *******",
        ),
        (
            "ConvertTo-SecureString -String:hunter2 -AsPlainText",
            "ConvertTo-SecureString -String:******* -AsPlainText",
        ),
        (
            "$p = convertto-securestring -a -f -str: \"hunter2\"; ls",
            "$p = convertto-securestring -a -f -str: \"*******\"; ls",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(hidden(input), expected, "{input}");
    }
    for line in [
        "$x | ConvertTo-SecureString -AsPlainText -Force; Get-Content a.txt",
        "($x | ConvertTo-SecureString -AsPlainText -Force) | Out-File key.txt",
        "ConvertTo-SecureString -AsPlainText -Force $plain",
        "ConvertTo-SecureString -AsPlainText -Force -String (Read-Host)",
        "ConvertTo-SecureString -Key",
    ] {
        assert_eq!(hidden(line), line);
    }
}

#[test]
fn a_value_is_hidden_to_the_end_of_its_word() {
    let cases = [
        ("mysql --password '$ecret' x", "mysql --password '******' x"),
        ("mysql --password \\$ecret x", "mysql --password ******* x"),
        (
            "Connect -Password 'it''s me' x",
            "Connect -Password '********' x",
        ),
        (
            "mysql --password 'it'\\''s me' x",
            "mysql --password '**********' x",
        ),
        (
            "mysql --password \"a\\\"b c\" x",
            "mysql --password \"******\" x",
        ),
        (
            "Connect -Token \"a`\"b c\" x",
            "Connect -Token \"******\" x",
        ),
        (
            "mysql --password hunter,2 shop",
            "mysql --password ******** shop",
        ),
        (
            "mysql --password hunter)2 shop",
            "mysql --password ******** shop",
        ),
        (
            "mysql --password ab'c d'e shop",
            "mysql --password ******** shop",
        ),
        ("(mysql --password abc)", "(mysql --password ***)"),
        ("mysql --password abc&&ls", "mysql --password ***&&ls"),
        (
            "bash -c 'mysql --password \"a b\"'",
            "bash -c 'mysql --password \"***\"'",
        ),
        (
            "bash -c \"mysql --password \\\"a b\\\"\"",
            "bash -c \"mysql --password \\\"***\\\"\"",
        ),
        ("  --password hunter2  shop", "  --password *******  shop"),
        ("  --password 'it''s", "  --password '*****"),
        (
            "echo \"don't\"; mysql --password 'a b' x",
            "echo \"don't\"; mysql --password '***' x",
        ),
        (
            "mysql --password=hunter,2 shop",
            "mysql --password=******** shop",
        ),
        (
            "Connect -Password:ab)c; $(run --token=abc)",
            "Connect -Password:****; $(run --token=***)",
        ),
        ("[\"--password=abc\", \"x\"]", "[\"--password=***\", \"x\"]"),
        ("DB_PASSWORD='$ecret' run", "DB_PASSWORD='******' run"),
        (
            "{\"password\": \"a\\\"b\", \"n\": 1}",
            "{\"password\": \"****\", \"n\": 1}",
        ),
        ("PASSWORD='it''s' run", "PASSWORD='*****' run"),
    ];
    for (input, expected) in cases {
        assert_eq!(hidden(input), expected, "{input}");
    }
}

#[test]
fn options_without_a_secret_beside_them_stay_readable() {
    for line in [
        "docker login --password-stdin registry.io",
        "psql --no-password shop",
        "gh auth status --show-token --hostname x",
        "tool --password $PASS",
        "tool --password \"$PASS\"",
        "tool --password %PASS%",
        "tool -Password (Read-Host -AsSecureString)",
        "tool --password < secret.txt",
        "tool --password",
        "llm --max-tokens 100",
        "docker build --secret id=aws,src=x .",
        "  -p, --password string        Password",
        "      --token string   Bearer token for the API",
        "      --password <password>",
        "  --password PASSWORD  Password of the database",
        "  --client-secret API_SECRET   Secret of the application",
        "tool --password ^",
        "tool --password `",
        "one-password unlock",
        "Get-Content -Path token.txt",
    ] {
        assert_eq!(hidden(line), line);
    }
}

#[test]
fn private_key_bodies_and_user_literals_are_hidden() {
    let key =
        "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\nBBBB\n-----END OPENSSH PRIVATE KEY-----\nok";
    assert_eq!(
        hidden(key),
        "-----BEGIN OPENSSH PRIVATE KEY-----\n****\n****\n-----END OPENSSH PRIVATE KEY-----\nok"
    );
    let redactor = Redactor::new(vec!["corp-internal".to_string(), String::new()]);
    assert_eq!(
        redactor.text("ssh corp-internal.host"),
        "ssh *************.host"
    );
    assert!(redactor.ranges("nothing here").is_empty());
}

#[test]
fn blocks_are_redacted_in_the_command_output_and_links() {
    let output = "\x1b]8;;https://x.test/?token=s3cr3t\x1b\\link\x1b]8;;\x1b\\ password=hunter2\r\n-----BEGIN RSA PRIVATE KEY-----\r\nMIIEsecret\r\n-----END RSA PRIVATE KEY-----\r\nplain ñ line\r\n";
    let mut block = support::block("export API_TOKEN=abc", output);
    Redactor::default().block(&mut block);
    assert_eq!(block.info.command, "export API_TOKEN=***");
    let texts: Vec<&str> = block.lines.iter().map(|line| line.text()).collect();
    assert_eq!(texts[0], "link password=*******");
    assert!(block.lines[0].hyperlinks().is_empty());
    assert_eq!(texts[1], "-----BEGIN RSA PRIVATE KEY-----");
    assert_eq!(texts[2], "**********");
    assert_eq!(texts[3], "-----END RSA PRIVATE KEY-----");
    assert_eq!(texts[4], "plain ñ line");
}

#[test]
fn user_prefix_entries_hide_the_token_after_the_prefix() {
    let redactor = Redactor::from_entries(&["sk_live_*".to_string(), "hunter22".to_string()]);
    assert_eq!(
        redactor.text("key=sk_live_AbC-12.x/y+z= done"),
        "key=********************* done"
    );
    assert_eq!(redactor.text("sk_live_ alone"), "******** alone");
    assert_eq!(redactor.text("say hunter22!"), "say ********!");
    assert_eq!(redactor.text("sk_test_abc"), "sk_test_abc");
}

#[test]
fn user_entries_inside_longer_words_and_beside_built_in_matches_merge() {
    let redactor = Redactor::from_entries(&["corp".to_string(), "AKIA*".to_string()]);
    assert_eq!(redactor.text("xcorpx"), "x****x");
    let aws = "AKIAABCDEFGHIJKLMNOP";
    assert_eq!(redactor.text(aws), "*".repeat(aws.len()));
    assert_eq!(redactor.ranges(&format!("{aws} corp")), vec![0..20, 21..25]);
}

#[test]
fn user_entries_respect_utf8_boundaries() {
    let redactor = Redactor::from_entries(&["clé*".to_string(), "ñandú".to_string()]);
    assert_eq!(redactor.text("una clé9x y ñandú."), "una ***** y *****.");
    for range in redactor.ranges("ñandú clé") {
        assert!("ñandú clé".is_char_boundary(range.start));
        assert!("ñandú clé".is_char_boundary(range.end));
    }
}

#[test]
fn unusable_user_entries_are_skipped_but_secrets_stay_literal() {
    let redactor = Redactor::from_entries(&[
        "x".to_string(),
        "*".to_string(),
        "a*".to_string(),
        String::new(),
    ]);
    assert_eq!(redactor, Redactor::default());
    let secrets = Redactor::new(vec!["pa*ss".to_string(), "end*".to_string()]);
    assert_eq!(secrets.text("pa*ss endless end*"), "***** endless ****");
    let both =
        Redactor::from_entries(&["tok_*".to_string()]).with_literals(vec!["s3cr3t".to_string()]);
    assert_eq!(both.text("tok_1 s3cr3t"), "***** ******");
}
