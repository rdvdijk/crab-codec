use std::process::Command;

#[test]
fn reports_failure_while_no_commands_exist() {
    let output = Command::new(env!("CARGO_BIN_EXE_crab")).output().unwrap();

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}
