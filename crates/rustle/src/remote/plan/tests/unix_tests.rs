use super::*;

#[test]
fn a_failing_or_slow_probe_resolves_nothing() {
    let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
    let probe = |program: &str, args: &[&str]| SshCommand {
        program: program.to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        env: Vec::new(),
    };
    let printed = resolve_effective(
        &probe(
            "/bin/sh",
            &["-c", "printf 'hostname 192.0.2.4\\nport 2200\\n'"],
        ),
        &env,
    );
    assert_eq!(printed.hostname.as_deref(), Some("192.0.2.4"));
    assert_eq!(printed.port, Some(2200));
    let failed = resolve_effective(
        &probe("/bin/sh", &["-c", "echo 'hostname x'; exit 1"]),
        &env,
    );
    assert_eq!(failed, Effective::default());
    let started = Instant::now();
    let slow = resolve_effective(&probe("/bin/sh", &["-c", "exec sleep 20"]), &env);
    assert_eq!(slow, Effective::default());
    assert!(started.elapsed() < EFFECTIVE_TIMEOUT + Duration::from_secs(2));
    let missing = resolve_effective(&probe("/nonexistent/ssh", &[]), &env);
    assert_eq!(missing, Effective::default());
}
