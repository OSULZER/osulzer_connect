//! Windows: the released program is a window program, so no console window opens beside it.
//! Two things follow from that and are handled here: the command line modes (`mcp`, `ftp`, `ctl`,
//! `--help`) write into the console they were started from, and helper programs the app starts
//! do not open a console window of their own.

/// Use the console this program was started from, if there is one. Output that goes into a pipe
/// or a file is not touched.
pub fn attach_to_parent() {
    #[cfg(windows)]
    {
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        unsafe extern "system" {
            fn AttachConsole(process: u32) -> i32;
        }
        // SAFETY: a plain Win32 call without pointers; it fails harmlessly without a parent console.
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// A helper program that is started without a console window of its own.
pub fn quiet(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_quiet_helper_program_still_runs_and_its_output_is_read() {
        let mut c = if cfg!(windows) { std::process::Command::new("cmd") } else { std::process::Command::new("sh") };
        c.arg(if cfg!(windows) { "/C" } else { "-c" }).arg("echo hello");
        let out = super::quiet(&mut c).output().unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello");
    }
}
