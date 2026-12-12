//! Windows: a detached holder, a console control handler while a command
//! runs, the job objects that keep a job's entry alive and carry low compute
//! mode's limits, the job object that holds every job to the memory cap, the
//! kind of drive the state lives on, and where the Windows directory is.
//!
//! Not run locally: CI's windows runner is the only verification.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, FALSE, HANDLE, HANDLE_FLAG_INHERIT,
    SetHandleInformation, SetLastError, TRUE,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_AFFINITY,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_LIMIT_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectBasicLimitInformation, JobObjectExtendedLimitInformation, OpenJobObjectW,
    QueryInformationJobObject, SetInformationJobObject,
};
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessAffinityMask, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
};
use windows_sys::core::BOOL;

// Process creation flags (winbase.h), fixed by the Win32 ABI.
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
// GetDriveTypeW's answer for a network drive (winbase.h), fixed by the Win32
// ABI.
const DRIVE_REMOTE: u32 = 4;
// Job object access rights (winnt.h), fixed by the Win32 ABI.
const JOB_OBJECT_SET_ATTRIBUTES: u32 = 0x0002;
const JOB_OBJECT_ASSIGN_PROCESS: u32 = 0x0001;
const JOB_OBJECT_QUERY: u32 = 0x0004;

/// The limits low compute mode puts on a job object.
const LOW_COMPUTE_LIMITS: u32 = JOB_OBJECT_LIMIT_AFFINITY | JOB_OBJECT_LIMIT_PRIORITY_CLASS;

/// Ctrl+C and Ctrl+Break reach every process on the console, the command too:
/// gatr outlives them and reports the command's status. Close, logoff and
/// shutdown keep their default handling.
unsafe extern "system" fn survive(ctrl: u32) -> BOOL {
    if ctrl == CTRL_C_EVENT || ctrl == CTRL_BREAK_EVENT {
        TRUE
    } else {
        FALSE
    }
}

/// Console control handling for the time a command runs; see [`survive`].
/// A handler is not inherited, unlike ignoring Ctrl+C with a null handler,
/// so the command keeps its default handling. Dropping it removes the
/// handler.
pub struct SignalGuard;

impl SignalGuard {
    pub fn install() -> io::Result<SignalGuard> {
        // SAFETY: `survive` has the signature PHANDLER_ROUTINE requires and
        // touches no state.
        if unsafe { SetConsoleCtrlHandler(Some(survive), TRUE) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(SignalGuard)
    }

    /// Nothing to forward on Windows: there is no SIGTERM to pass on.
    pub fn set_child(&self, _pid: u32) {}

    /// Nothing to stop forwarding on Windows; the caller's wait does the
    /// waiting.
    pub fn wait_exited(&self, _pid: u32) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        // SAFETY: removes the handler `install` added.
        unsafe {
            SetConsoleCtrlHandler(Some(survive), FALSE);
        }
    }
}

/// On Windows the holder is detached when it is created.
pub fn detach_self() -> io::Result<()> {
    Ok(())
}

/// Create the holder without a console and in a process group of its own, so
/// the console's Ctrl+C does not reach it, and stop it inheriting this
/// process's own standard handles: a caller reading this process's output to
/// the end would otherwise wait for the holder to exit.
pub fn detach_command(cmd: &mut Command) {
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle returns this process's handle (or null or
        // INVALID_HANDLE_VALUE, which SetHandleInformation rejects harmlessly);
        // clearing its inherit flag changes nothing about its use here.
        unsafe {
            let handle = GetStdHandle(which);
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// `s` as a NUL-terminated UTF-16 string.
fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain([0]).collect()
}

/// Take ownership of a handle a Win32 call returned, or of its error when it
/// returned none.
fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a handle just returned to this process, open, and
    // owned by nothing else.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

/// An inheritable handle to the job object `name`, created when there is
/// none: with all access, whether it was created or opened.
fn create_inheritable(name: &str) -> io::Result<(OwnedHandle, bool)> {
    let name = wide(name);
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: TRUE,
    };
    // SAFETY: SetLastError only sets this thread's last error. Cleared so
    // that ERROR_ALREADY_EXISTS below can only come from this call. Both
    // pointers are valid for CreateJobObjectW: `attributes` is a complete
    // SECURITY_ATTRIBUTES, `name` is NUL-terminated.
    let raw = unsafe {
        SetLastError(0);
        CreateJobObjectW(&attributes, name.as_ptr())
    };
    // Read before anything else can change the thread's last error.
    let existed = io::Error::last_os_error().raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32);
    Ok((owned(raw)?, existed))
}

/// Add this process to job object `job`.
fn assign_self(job: &OwnedHandle) -> io::Result<()> {
    // SAFETY: `job` is an open job object handle with JOB_OBJECT_ASSIGN_PROCESS
    // access, and GetCurrentProcess returns a pseudo-handle that needs no
    // closing.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The job object that holds every job to the memory cap (see `memory.rs`):
/// each job's own job object nests in it (nested jobs, Windows 8 and later),
/// so its job memory limit holds the committed memory (not the resident
/// memory) of all of them together. Its `Local\` name makes it one group per
/// logon session.
///
/// Its handle is inheritable, for the reason [`JobObject`]'s is: its name
/// lasts while a handle is open, and the jobs' commands keep it open.
pub struct MemoryGroup {
    handle: OwnedHandle,
}

impl MemoryGroup {
    /// The job object `name`, created (with no limits) when there is none.
    pub fn open_or_create(name: &str) -> io::Result<MemoryGroup> {
        create_inheritable(name).map(|(handle, _)| MemoryGroup { handle })
    }

    /// The job object `name`, or `None` when no job holds it open. Opened
    /// with every right its methods use, joining included.
    pub fn open(name: &str) -> io::Result<Option<MemoryGroup>> {
        let access = JOB_OBJECT_ASSIGN_PROCESS | JOB_OBJECT_QUERY | JOB_OBJECT_SET_ATTRIBUTES;
        Ok(open_job_object(name, access)?.map(|handle| MemoryGroup { handle }))
    }

    /// Hold the processes in it to `cap` bytes of committed memory together,
    /// or (`None`) lift that limit, keeping every other limit it has. The
    /// limit holds the processes already in it at once.
    pub fn set_limit(&self, cap: Option<u64>) -> io::Result<()> {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        // SAFETY: `handle` is an open job object handle with query access;
        // `info` is a writable buffer of exactly the size passed, of the type
        // this class fills in.
        let queried = unsafe {
            QueryInformationJobObject(
                self.handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                size,
                std::ptr::null_mut(),
            )
        };
        if queried == 0 {
            return Err(io::Error::last_os_error());
        }
        match cap {
            Some(cap) => {
                info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
                info.JobMemoryLimit = usize::try_from(cap).map_err(io::Error::other)?;
            }
            None => {
                info.BasicLimitInformation.LimitFlags &= !JOB_OBJECT_LIMIT_JOB_MEMORY;
                info.JobMemoryLimit = 0;
            }
        }
        // SAFETY: as above, with set-attributes access; `info` is a complete
        // structure of exactly the size passed, of the type this class takes.
        let set = unsafe {
            SetInformationJobObject(
                self.handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size,
            )
        };
        if set == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Add this process to it, before its own job object is made: that one
    /// then nests in this one. A process may join a job only while that job
    /// is empty or already in the process's own chain of nested jobs; and
    /// the first to join from inside a job would make the group a child of
    /// that job, so `memory.rs` joins only from a process in none.
    pub fn join(&self) -> io::Result<()> {
        assign_self(&self.handle)
    }
}

/// A named job object this process has joined, so that the command it spawns
/// next, and everything that command starts, are members too: membership is
/// inherited, and no member can leave. Joining before spawning, rather than
/// assigning the command once it runs, leaves no moment in which the command
/// could start a process outside the job.
///
/// Its handle is inheritable: a job object's name lasts only while a handle
/// to it is open (the object manager's rule for named objects, which no test
/// here observes directly), so the command, and whatever it starts with
/// inherited handles (as `std` and most runtimes do), keep it findable by
/// [`job_object_running`] after this process has died. It is created without
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: closing the handle ends nothing.
pub struct JobObject {
    handle: OwnedHandle,
}

impl JobObject {
    /// Create the job object `name` and add this process to it. A name that
    /// is taken already is refused: the job object would not be this job's.
    pub fn create_and_join(name: &str) -> io::Result<JobObject> {
        let (handle, existed) = create_inheritable(name)?;
        if existed {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "another job object has that name",
            ));
        }
        assign_self(&handle)?;
        Ok(JobObject { handle })
    }

    /// Put low compute mode's limits on this job object: every process in it
    /// runs at the Idle priority class, on the CPUs of `affinity` only.
    pub fn limit_low_compute(&self, affinity: usize) -> io::Result<()> {
        limit_low_compute(&self.handle, affinity)
    }
}

/// This process's affinity mask.
pub fn process_affinity() -> io::Result<usize> {
    let (mut process, mut system) = (0usize, 0usize);
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no
    // closing; both pointers are to writable locals.
    if unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(process)
}

/// Job object `job`'s basic limits.
fn basic_limits(job: &OwnedHandle) -> io::Result<JOBOBJECT_BASIC_LIMIT_INFORMATION> {
    let mut info = JOBOBJECT_BASIC_LIMIT_INFORMATION::default();
    // SAFETY: `job` is an open job object handle; `info` is a writable buffer
    // of exactly the size passed, of the type this class fills in.
    let queried = unsafe {
        QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicLimitInformation,
            (&raw mut info).cast(),
            size_of::<JOBOBJECT_BASIC_LIMIT_INFORMATION>() as u32,
            std::ptr::null_mut(),
        )
    };
    if queried == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

/// Set job object `job`'s basic limits to `info`. The job object applies them
/// to the processes already in it at once.
fn set_basic_limits(job: &OwnedHandle, info: &JOBOBJECT_BASIC_LIMIT_INFORMATION) -> io::Result<()> {
    // SAFETY: `job` is an open job object handle; `info` is a complete
    // structure of exactly the size passed, of the type this class takes.
    let set = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicLimitInformation,
            (&raw const *info).cast(),
            size_of::<JOBOBJECT_BASIC_LIMIT_INFORMATION>() as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Add low compute mode's limits to `job`'s, keeping any others it has.
fn limit_low_compute(job: &OwnedHandle, affinity: usize) -> io::Result<()> {
    let mut info = basic_limits(job)?;
    info.LimitFlags |= LOW_COMPUTE_LIMITS;
    info.Affinity = affinity;
    info.PriorityClass = IDLE_PRIORITY_CLASS;
    set_basic_limits(job, &info)
}

/// Lift low compute mode's limits from `job`, if it has them, and return
/// whether it had. Its processes are first set to the Normal priority class
/// on the CPUs of `affinity`, through the same limits, since lifting a limit
/// leaves each process where the limit put it.
fn lift_low_compute(job: &OwnedHandle, affinity: usize) -> io::Result<bool> {
    let mut info = basic_limits(job)?;
    if info.LimitFlags & LOW_COMPUTE_LIMITS == 0 {
        return Ok(false);
    }
    info.LimitFlags |= LOW_COMPUTE_LIMITS;
    info.Affinity = affinity;
    info.PriorityClass = NORMAL_PRIORITY_CLASS;
    set_basic_limits(job, &info)?;
    info.LimitFlags &= !LOW_COMPUTE_LIMITS;
    info.Affinity = 0;
    info.PriorityClass = 0;
    set_basic_limits(job, &info)?;
    Ok(true)
}

/// What [`follow_mode`] should do to a job object.
pub enum JobLimits {
    /// Low compute mode's limits, on the CPUs of this affinity mask.
    Low(usize),
    /// None of them, back on the CPUs of this affinity mask.
    Lifted(usize),
}

/// Change the limits of the running job object `name` to `limits`. `None` when
/// there is no such job object; else whether its limits changed (lifting
/// changes nothing on a job object that has none).
pub fn follow_mode(name: &str, limits: JobLimits) -> io::Result<Option<bool>> {
    let Some(job) = open_job_object(name, JOB_OBJECT_QUERY | JOB_OBJECT_SET_ATTRIBUTES)? else {
        return Ok(None);
    };
    match limits {
        JobLimits::Low(affinity) => limit_low_compute(&job, affinity).map(|()| Some(true)),
        JobLimits::Lifted(affinity) => lift_low_compute(&job, affinity).map(Some),
    }
}

/// The job object `name`, opened with `access`, or `None` if there is none.
fn open_job_object(name: &str, access: u32) -> io::Result<Option<OwnedHandle>> {
    let name = wide(name);
    // SAFETY: `name` is NUL-terminated and outlives the call.
    let raw = unsafe { OpenJobObjectW(access, FALSE, name.as_ptr()) };
    match owned(raw) {
        Ok(handle) => Ok(Some(handle)),
        Err(err) if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Whether the job object `name` exists and has processes running in it.
pub fn job_object_running(name: &str) -> io::Result<bool> {
    let Some(handle) = open_job_object(name, JOB_OBJECT_QUERY)? else {
        return Ok(false);
    };
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    // SAFETY: `handle` is open with JOB_OBJECT_QUERY; `info` is a writable
    // buffer of exactly the size passed, of the type this class fills in.
    let queried = unsafe {
        QueryInformationJobObject(
            handle.as_raw_handle(),
            JobObjectBasicAccountingInformation,
            (&raw mut info).cast(),
            size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            std::ptr::null_mut(),
        )
    };
    if queried == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.ActiveProcesses > 0)
}

/// Whether this process runs in any job object at all.
pub fn in_any_job_object() -> io::Result<bool> {
    let mut member: BOOL = FALSE;
    // SAFETY: a null job handle asks about any job, as IsProcessInJob
    // documents; GetCurrentProcess returns a pseudo-handle that needs no
    // closing; `member` is a writable BOOL.
    if unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut member) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(member != FALSE)
}

/// Whether this process runs in the job object `name`.
pub fn in_job_object(name: &str) -> io::Result<bool> {
    let Some(handle) = open_job_object(name, JOB_OBJECT_QUERY)? else {
        return Ok(false);
    };
    let mut member: BOOL = FALSE;
    // SAFETY: `handle` is open with JOB_OBJECT_QUERY, as IsProcessInJob
    // requires; GetCurrentProcess returns a pseudo-handle that needs no
    // closing; `member` is a writable BOOL.
    if unsafe { IsProcessInJob(GetCurrentProcess(), handle.as_raw_handle(), &mut member) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(member != FALSE)
}

/// The longest path Windows takes, in UTF-16 units (extended-length paths),
/// fixed by the Win32 API.
const MAX_LONG_PATH: usize = 32_768;

/// `"a network drive"` when `path` is on one (a mapped drive letter, a UNC
/// share), else `None`.
pub fn network_fs(path: &Path) -> io::Result<Option<String>> {
    // Made absolute first: the root of a relative path is longer than it.
    let absolute = std::path::absolute(path)?;
    let wide_path: Vec<u16> = absolute.as_os_str().encode_wide().chain([0]).collect();
    // As long as any path can be: a junction's volume may have a longer root.
    let mut root = vec![0u16; MAX_LONG_PATH];
    let len = u32::try_from(root.len()).map_err(io::Error::other)?;
    // SAFETY: `wide_path` is NUL-terminated; `root` is writable for `len`
    // UTF-16 units, the length passed, and GetVolumePathNameW writes a
    // NUL-terminated string within it.
    if unsafe { GetVolumePathNameW(wide_path.as_ptr(), root.as_mut_ptr(), len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `root` holds the NUL-terminated root GetVolumePathNameW wrote.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    Ok((kind == DRIVE_REMOTE).then(|| "a network drive".to_owned()))
}

/// The system's shared Windows directory (`C:\Windows`), as the system has
/// it rather than the environment's `SystemRoot`. GetSystemWindowsDirectoryW
/// rather than GetWindowsDirectoryW, which can answer a private one per user
/// to a program that is not Terminal Server aware.
pub fn windows_directory() -> io::Result<PathBuf> {
    let mut dir = vec![0u16; MAX_LONG_PATH];
    let size = u32::try_from(dir.len()).map_err(io::Error::other)?;
    // SAFETY: `dir` is writable for `size` UTF-16 units, the size passed;
    // GetSystemWindowsDirectoryW writes at most that many.
    let len = unsafe { GetSystemWindowsDirectoryW(dir.as_mut_ptr(), size) };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    // A length of `size` or more is the size it needed, when `dir` was too
    // short: no path is that long, but read nothing past it if one were.
    let len = usize::try_from(len).map_err(io::Error::other)?;
    let Some(dir) = dir.get(..len).filter(|_| len < dir.len()) else {
        return Err(io::Error::other("the Windows directory's path is too long"));
    };
    Ok(PathBuf::from(OsString::from_wide(dir)))
}

/// A command's exit code, all 32 bits of it.
pub fn exit_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(crate::exit::USAGE.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::ExitStatusExt;

    #[test]
    fn exit_codes_keep_all_32_bits() {
        assert_eq!(exit_code(ExitStatus::from_raw(3)), 3);
        assert_eq!(
            exit_code(ExitStatus::from_raw(0xC000_013A)),
            0xC000_013A_u32 as i32
        );
    }

    #[test]
    fn a_missing_job_object_is_not_running_and_has_no_members() {
        let name = r"Local\gatr-test-no-such-job-object";
        assert!(!job_object_running(name).unwrap());
        assert!(!in_job_object(name).unwrap());
        assert!(follow_mode(name, JobLimits::Lifted(1)).unwrap().is_none());
    }

    #[test]
    fn this_process_has_an_affinity_and_a_console_handler_comes_and_goes() {
        assert_ne!(process_affinity().unwrap(), 0);
        drop(SignalGuard::install().unwrap());
    }

    #[test]
    fn the_windows_directory_is_system_roots() {
        let dir = windows_directory().unwrap();
        let root = std::env::var_os("SystemRoot").unwrap();
        assert!(
            dir.as_os_str().eq_ignore_ascii_case(&root),
            "{} is not {}",
            dir.display(),
            root.to_string_lossy()
        );
        assert!(dir.join("System32").is_dir());
    }

    #[test]
    fn a_local_directory_is_not_on_a_network_drive() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(network_fs(dir.path()).unwrap(), None);
        // Relative to the current directory, which is local too.
        assert_eq!(network_fs(Path::new(".")).unwrap(), None);
    }
}
