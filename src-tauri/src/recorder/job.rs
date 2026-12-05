//! The job object that ties the capture worker's life to the daemon's.
//!
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` makes Windows terminate every process
//! in the job when the last handle to it closes. The daemon holds the only
//! handle, so however the daemon ends (a crash, Task Manager, the installer
//! killing it by name), the handle closes and the worker goes with it. A
//! worker is never left recording with nobody to stop it, and never left
//! writing a file the next daemon's startup recovery is about to repair
//! (#307).
//!
//! One job per worker, closed after the worker has exited, so closing it
//! kills nothing that was still wanted. The backend spawns `--capture-worker`
//! itself, so it has the `Child` and uses [`Job::contain`].

#[cfg(target_os = "windows")]
mod win {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::core::PCWSTR;

    /// An owned Win32 handle, closed on drop.
    struct Owned(HANDLE);

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this value and closed only here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// An anonymous job with kill-on-close set.
    pub struct Job(Owned);

    // SAFETY: a job handle is a kernel handle; any thread may use or close it.
    unsafe impl Send for Job {}

    impl Job {
        /// An empty job that kills whatever is in it when it is dropped.
        fn new() -> Result<Job, String> {
            // SAFETY: no security attributes and no name: a fresh, unnamed
            // job whose only handle is the one returned.
            let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
                .map_err(|e| format!("CreateJobObjectW: {e}"))?;
            let job = Job(Owned(handle));

            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `limits` is a live JOBOBJECT_EXTENDED_LIMIT_INFORMATION
            // for the duration of the call, and the length passed is its size.
            unsafe {
                SetInformationJobObject(
                    job.0.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            }
            .map_err(|e| format!("SetInformationJobObject: {e}"))?;
            Ok(job)
        }

        /// Creates a job and puts `child` in it.
        pub fn contain(child: &Child) -> Result<Job, String> {
            let job = Job::new()?;
            // SAFETY: `child` owns a live process handle for as long as it is
            // borrowed here, and `job.0` is the job created above.
            unsafe { AssignProcessToJobObject(job.0.0, HANDLE(child.as_raw_handle())) }
                .map_err(|e| format!("AssignProcessToJobObject: {e}"))?;
            Ok(job)
        }
    }
}

#[cfg(target_os = "windows")]
pub use win::Job;
