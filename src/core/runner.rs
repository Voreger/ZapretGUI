use crate::core::strategy::LaunchSpec;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct Runner {
    child: Mutex<Option<Child>>,
    /// Job Object с флагом KILL_ON_JOB_CLOSE: если приложение завершится
    /// аварийно, winws не останется висеть в системе.
    job: HANDLE,
}

// HANDLE — это просто значение ОС; доступ к процессу синхронизирован Mutex,
// а закрытие job происходит только при уничтожении последнего Arc<Runner>.
unsafe impl Send for Runner {}
unsafe impl Sync for Runner {}

impl Drop for Runner {
    fn drop(&mut self) {
        if !self.job.is_null() {
            unsafe {
                CloseHandle(self.job);
            }
        }
    }
}

impl Runner {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            child: Mutex::new(None),
            job: create_kill_on_close_job(),
        })
    }

    pub fn start<F>(self: &Arc<Self>, spec: &LaunchSpec, on_line: F) -> Result<(), String>
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        {
            let mut guard = self.child.lock().unwrap();
            if let Some(child) = guard.as_mut() {
                if child.try_wait().ok().flatten().is_none() {
                    return Err("стратегия уже запущена".into());
                }
                *guard = None;
            }
        }

        let mut command = Command::new(&spec.binary);
        command
            .current_dir(&spec.working_dir)
            .raw_arg(&spec.args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command
            .spawn()
            .map_err(|e| format!("не удалось запустить {}: {e}", spec.binary.display()))?;

        if !self.job.is_null() {
            unsafe {
                AssignProcessToJobObject(self.job, child.as_raw_handle() as HANDLE);
            }
        }

        let cb: Arc<dyn Fn(String) + Send + Sync> = Arc::new(on_line);
        if let Some(out) = child.stdout.take() {
            pump(out, cb.clone());
        }
        if let Some(err) = child.stderr.take() {
            pump(err, cb);
        }

        *self.child.lock().unwrap() = Some(child);
        Ok(())
    }

    pub fn stop(&self) -> Result<(), String> {
        let mut guard = self.child.lock().unwrap();
        let Some(mut child) = guard.take() else {
            return Ok(());
        };
        child
            .kill()
            .map_err(|e| format!("не удалось остановить процесс: {e}"))?;
        let _ = child.wait();
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        let mut guard = self.child.lock().unwrap();
        if let Some(child) = guard.as_mut() {
            match child.try_wait() {
                Ok(None) => return true,
                _ => {
                    *guard = None;
                }
            }
        }
        false
    }
}

fn pump<R>(reader: R, on_line: Arc<dyn Fn(String) + Send + Sync>)
where
    R: Read + Send + 'static,
{
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    let line = line.trim_end_matches(['\r', '\n']);
                    if !line.is_empty() {
                        on_line(line.to_string());
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn create_kill_on_close_job() -> HANDLE {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return std::ptr::null_mut();
        }

        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            CloseHandle(job);
            return std::ptr::null_mut();
        }
        job
    }
}
