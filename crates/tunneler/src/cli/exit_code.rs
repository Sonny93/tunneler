//! The exit codes of the `tunneler` command, as documented in `--help`.

/// Everything went well.
pub const SUCCESS: u8 = 0;
/// Something failed; the message on stderr says what.
pub const ERROR: u8 = 1;
/// The command line is invalid. Returned by the argument parser itself.
pub const USAGE: u8 = 2;
/// The command needs the daemon and it is not running.
pub const DAEMON_NOT_RUNNING: u8 = 3;
/// `up`: at least one tunnel failed to start. `devslot`: a web port failed
/// or is blocked (not a port below 1024, which is skipped by design).
pub const TARGETS_FAILED: u8 = 4;
/// A confirmation is needed but cannot be asked: not a terminal and no `--yes`.
pub const CONFIRMATION_REQUIRED: u8 = 5;
/// The command timed out waiting for the daemon, the tunnels or a command on
/// the host (`devslot`).
pub const TIMED_OUT: u8 = 6;
/// `check`: the target of the tunnel does not answer. `devslot`: the server of
/// the instance does not answer, so the browser was not opened.
pub const TARGET_UNREACHABLE: u8 = 7;
/// `open`, `devslot`: the tunnel did not become ready or the browser could not
/// be launched.
pub const OPEN_FAILED: u8 = 8;
/// `open --with`: no such application is available.
pub const UNKNOWN_OPENER: u8 = 9;

/// The exit codes in the form `--help` shows them.
pub fn describe_exit_codes() -> String {
    [
        (SUCCESS, "success"),
        (ERROR, "error"),
        (USAGE, "invalid usage"),
        (DAEMON_NOT_RUNNING, "the daemon is not running"),
        (TARGETS_FAILED, "some tunnels failed to start or are blocked by another program (up), or some web ports of the instance failed or are blocked (devslot); a tunnel provided by an external ssh counts as started"),
        (
            CONFIRMATION_REQUIRED,
            "confirmation required but not possible: not a terminal, pass --yes (quit, purge, import)",
        ),
        (TIMED_OUT, "timed out waiting, or the command on the host timed out (devslot)"),
        (TARGET_UNREACHABLE, "the target of the tunnel does not answer (check), or the server of the instance does not answer and the browser was not opened (devslot)"),
        (UNKNOWN_OPENER, "the application asked for with --with is not available (open)"),
        (OPEN_FAILED, "the tunnel did not become ready or the browser could not be launched (open, devslot)"),
    ]
    .map(|(code, meaning)| format!("  {code}  {meaning}"))
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_list_every_code_with_its_meaning_when_describing_exit_codes() {
        let description = describe_exit_codes();

        assert!(
            [
                SUCCESS,
                ERROR,
                USAGE,
                DAEMON_NOT_RUNNING,
                TARGETS_FAILED,
                CONFIRMATION_REQUIRED,
                TIMED_OUT,
                TARGET_UNREACHABLE,
                OPEN_FAILED,
                UNKNOWN_OPENER
            ]
            .iter()
            .all(|code| description.contains(&format!("  {code}  ")))
        );
    }
}
