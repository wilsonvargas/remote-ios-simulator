//! `rsim.com`: runs the `rsim.exe` next to it.
//!
//! Terminals do not wait for `rsim.exe`, because it has windows. When someone writes `rsim`, they
//! look for a `.com` first, so they find this program and wait for it.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    windows::main()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Only Windows needs this program");
}

#[cfg(windows)]
mod windows {
    use std::{
        env,
        ffi::OsString,
        io,
        process::{Command, ExitCode},
        ptr,
    };

    use windows_sys::Win32::System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::GetCurrentProcess,
    };

    pub fn main() -> ExitCode {
        let arguments: Vec<OsString> = env::args_os().skip(1).collect();
        // Otherwise it opens a window, and the terminal can be used meanwhile.
        let waits = arguments.iter().any(|argument| {
            let text = argument.to_str().unwrap_or_default();
            matches!(text, "run" | "help" | "--help" | "-h" | "--version" | "-V")
        });
        match launch(&arguments, waits) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("Could not run rsim.exe: {error}");
                ExitCode::FAILURE
            }
        }
    }

    fn launch(arguments: &[OsString], waits: bool) -> io::Result<ExitCode> {
        let mut command = Command::new(env::current_exe()?.with_file_name("rsim.exe"));
        command.args(arguments);
        if !waits {
            command.spawn()?;
            return Ok(ExitCode::SUCCESS);
        }
        end_together()?;
        let status = command.status()?;
        // The codes of Windows can be larger than what fits here.
        let code = status.code().map(|code| u8::try_from(code).unwrap_or(1));
        Ok(ExitCode::from(code.unwrap_or(1)))
    }

    /// Makes what this program starts end with it, as when an editor stops it.
    fn end_together() -> io::Result<()> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the pointers are null, where that is allowed, or point to `limits`, whose size is
        // the one given. Nothing closes the job, so Windows does it when this program ends.
        let worked = unsafe {
            let job = CreateJobObjectW(ptr::null(), ptr::null());
            !job.is_null()
                && SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                ) != 0
                && AssignProcessToJobObject(job, GetCurrentProcess()) != 0
        };
        if worked {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}
