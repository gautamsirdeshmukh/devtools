//! `gates-sandbox <program> [args…]`: runs `program` as the sandbox user.
//!
//! Installed set-user-ID and set-group-ID to the sandbox user (`checks`, 1001), so the runner,
//! its own unprivileged user, can start repository commands as a user that can't read its memory
//! or environment, signal it, or write its files, in a container whose root holds no
//! capabilities. It sets the real, effective and saved ids to the sandbox user's (so nothing can
//! switch back), forbids gaining privileges again, and makes what the commands create
//! group-writable, for the runner (a member of the workspace volume's group) to clean up.

use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    // SAFETY: these calls take plain integers and have no memory-safety preconditions.
    let switched = unsafe {
        let (uid, gid) = (libc::geteuid(), libc::getegid());
        libc::setresgid(gid, gid, gid) == 0
            && libc::setresuid(uid, uid, uid) == 0
            && libc::getuid() == uid
            && libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
    };
    if !switched {
        eprintln!("gates-sandbox: can't switch to the sandbox user");
        return ExitCode::from(126);
    }
    // SAFETY: umask has no preconditions.
    unsafe { libc::umask(0o002) };
    let mut args = std::env::args_os().skip(1);
    let Some(program) = args.next() else {
        eprintln!("usage: gates-sandbox <program> [args…]");
        return ExitCode::from(2);
    };
    let error = Command::new(&program).args(args).exec();
    eprintln!("gates-sandbox: {}: {error}", program.to_string_lossy());
    ExitCode::from(127)
}
