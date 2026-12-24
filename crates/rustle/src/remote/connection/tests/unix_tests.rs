use super::*;

#[test]
fn an_attempt_reports_its_exit_and_a_reconnect_adds_a_block() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (handle, receiver) = start(attempt("echo first; exit 3", &log));
    assert_eq!(receiver.recv_timeout(WAIT), Ok(ConnectionNotice::Started));
    assert_eq!(ended(&receiver), 3);
    handle.connect(attempt("echo second", &log));
    assert_eq!(ended(&receiver), 0);
    let blocks = handle.terminal().lock().blocks().len();
    assert_eq!(blocks, 2);
    assert_eq!(
        *log.lock().unwrap(),
        ["spawned", "ended 3", "spawned", "ended 0"]
    );
    handle.close();
}

#[test]
fn disconnect_hangs_up_and_a_reconnect_while_alive_is_refused() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (handle, receiver) = start(attempt("sleep 30", &log));
    assert_eq!(receiver.recv_timeout(WAIT), Ok(ConnectionNotice::Started));
    handle.connect(attempt("echo never", &log));
    handle.disconnect();
    assert_eq!(ended(&receiver), 0);
    assert_eq!(
        *log.lock().unwrap(),
        [
            "spawned".to_string(),
            format!("ended {FAILED_TO_START}"),
            "ended 0".to_string()
        ]
    );
    handle.close();
}
