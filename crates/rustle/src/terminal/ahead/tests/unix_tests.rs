use super::*;

#[test]
fn a_bracketed_paste_stays_one_command() {
    everywhere(|start| {
        let mut rig = open(start, "");
        busy(&mut rig);
        rig.send(b"\x1b[200~echo one\recho two\x1b[201~\r");
        rig.open_gate();
        finished(&mut rig, 2);
        assert_eq!(
            typed_blocks(&rig)[1],
            ran("echo one\necho two", &["one", "two"])
        );
    });
}
