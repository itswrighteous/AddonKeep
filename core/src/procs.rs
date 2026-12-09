//! Knowing exactly which processes belong to the browser this app started, so they can be
//! counted, waited for and, if needed, stopped, and nothing else is ever touched.
//!
//! - Windows: the browser is put in a Job Object the moment it starts. Every process it starts
//!   afterwards belongs to the job too, the operating system itself counts them, and the job is
//!   set to end them if this app ever dies. Processes are never found by name.
//! - Linux: the browser gets its own process group; its members are read from /proc.
//! - Anything else: only the main process can be tracked, and the result says so.

use std::io;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

pub struct Group {
    child: Option<Child>,
    #[cfg(windows)]
    job: isize,
    #[cfg(unix)]
    pgid: u32,
    /// Highest number of processes seen at once.
    pub peak: usize,
    /// How the processes are tracked, in words.
    pub method: &'static str,
    /// True when every process of the browser can be counted, not just the main one.
    pub reliable: bool,
}

#[cfg(windows)]
mod win {
    #[repr(C)]
    pub struct BasicLimit {
        pub per_process_user_time: i64,
        pub per_job_user_time: i64,
        pub flags: u32,
        pub min_ws: usize,
        pub max_ws: usize,
        pub active_limit: u32,
        pub affinity: usize,
        pub priority: u32,
        pub scheduling: u32,
    }
    #[repr(C)]
    pub struct IoCounters {
        pub a: [u64; 6],
    }
    #[repr(C)]
    pub struct ExtendedLimit {
        pub basic: BasicLimit,
        pub io: IoCounters,
        pub process_memory: usize,
        pub job_memory: usize,
        pub peak_process: usize,
        pub peak_job: usize,
    }
    #[repr(C)]
    pub struct IdList {
        pub assigned: u32,
        pub listed: u32,
        pub ids: [usize; 128],
    }
    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateJobObjectW(attrs: *mut u8, name: *const u16) -> isize;
        pub fn SetInformationJobObject(job: isize, class: i32, info: *mut u8, len: u32) -> i32;
        pub fn AssignProcessToJobObject(job: isize, process: isize) -> i32;
        pub fn QueryInformationJobObject(job: isize, class: i32, info: *mut u8, len: u32, ret: *mut u32) -> i32;
        pub fn TerminateJobObject(job: isize, code: u32) -> i32;
        pub fn CloseHandle(h: isize) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        pub fn GetSystemMetrics(index: i32) -> i32;
    }
}

/// (left, top, width, height) of the whole desktop across every display, on Windows.
pub fn virtual_screen() -> Option<(i32, i32, i32, i32)> {
    #[cfg(windows)]
    unsafe {
        let (l, t, w, h) = (win::GetSystemMetrics(76), win::GetSystemMetrics(77), win::GetSystemMetrics(78), win::GetSystemMetrics(79));
        if w > 0 && h > 0 {
            return Some((l, t, w, h));
        }
    }
    None
}

/// Process ids in a job object (Windows). Empty when it cannot be read.
pub fn job_pids(job: isize) -> Vec<u32> {
    #[cfg(windows)]
    unsafe {
        if job != 0 {
            let mut list: win::IdList = std::mem::zeroed();
            let mut ret = 0u32;
            if win::QueryInformationJobObject(job, 3, &mut list as *mut _ as *mut u8, std::mem::size_of::<win::IdList>() as u32, &mut ret) != 0 {
                let n = (list.listed as usize).min(128);
                return list.ids[..n].iter().map(|x| *x as u32).collect();
            }
        }
    }
    let _ = job;
    Vec::new()
}

impl Group {
    pub fn launch(mut cmd: Command) -> io::Result<Group> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console window can appear
        }
        let child = cmd.spawn()?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            unsafe {
                let job = win::CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
                let mut ok = job != 0;
                if ok {
                    let mut info: win::ExtendedLimit = std::mem::zeroed();
                    info.basic.flags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    ok = win::SetInformationJobObject(job, 9, &mut info as *mut _ as *mut u8, std::mem::size_of::<win::ExtendedLimit>() as u32) != 0
                        && win::AssignProcessToJobObject(job, child.as_raw_handle() as isize) != 0;
                }
                if ok {
                    return Ok(Group { child: Some(child), job, peak: 1, method: "Windows job object", reliable: true });
                }
                if job != 0 {
                    win::CloseHandle(job);
                }
            }
            return Ok(Group { child: Some(child), job: 0, peak: 1, method: "main process only (the job object could not be set up)", reliable: false });
        }
        #[cfg(unix)]
        {
            let pgid = child.id();
            let linux = cfg!(target_os = "linux");
            Ok(Group { child: Some(child), pgid, peak: 1, method: if linux { "process group (/proc)" } else { "main process only" }, reliable: linux })
        }
    }

    /// The browser's job object (Windows), for the look-only window watcher. 0 when there is none.
    pub fn job_handle(&self) -> isize {
        #[cfg(windows)]
        {
            self.job
        }
        #[cfg(not(windows))]
        {
            0
        }
    }

    pub fn main_pid(&self) -> u32 {
        self.child.as_ref().map(|c| c.id()).unwrap_or(0)
    }

    /// The browser's main process is still running.
    pub fn main_alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Process ids of every process of this browser that is still running.
    pub fn pids(&mut self) -> Vec<u32> {
        // (reaping the main process first, so it isn't counted as alive when it has exited)
        #[cfg_attr(unix, allow(unused_variables))]
        let main_alive = self.main_alive();
        #[cfg(windows)]
        unsafe {
            if self.job != 0 {
                let mut list: win::IdList = std::mem::zeroed();
                let mut ret = 0u32;
                if win::QueryInformationJobObject(self.job, 3, &mut list as *mut _ as *mut u8, std::mem::size_of::<win::IdList>() as u32, &mut ret) != 0 {
                    let n = (list.listed as usize).min(128);
                    let ids: Vec<u32> = list.ids[..n].iter().map(|x| *x as u32).collect();
                    self.peak = self.peak.max(ids.len());
                    return ids;
                }
            }
            return if main_alive { vec![self.main_pid()] } else { vec![] };
        }
        #[cfg(unix)]
        {
            let mut out = Vec::new();
            #[cfg(target_os = "linux")]
            if let Ok(dir) = std::fs::read_dir("/proc") {
                for e in dir.flatten() {
                    let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
                    let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else { continue };
                    // "pid (comm) S ppid pgrp ..." - comm may contain spaces and brackets
                    let Some(after) = stat.rfind(')').map(|i| &stat[i + 1..]) else { continue };
                    let mut it = after.split_whitespace();
                    let (state, _ppid, pgrp) = (it.next(), it.next(), it.next().and_then(|s| s.parse::<u32>().ok()));
                    if pgrp == Some(self.pgid) && state != Some("Z") && state != Some("X") {
                        out.push(pid);
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            if main_alive {
                out.push(self.main_pid());
            }
            self.peak = self.peak.max(out.len());
            out
        }
    }

    pub fn active(&mut self) -> usize {
        self.pids().len()
    }

    /// Stops every process proven to belong to this browser. Returns how many were running.
    pub fn terminate(&mut self) -> usize {
        let n = self.active();
        #[cfg(windows)]
        unsafe {
            if self.job != 0 {
                win::TerminateJobObject(self.job, 1);
            } else if let Some(c) = self.child.as_mut() {
                let _ = c.kill();
            }
        }
        #[cfg(unix)]
        {
            // only this browser's own process group; never anything found by name
            let _ = Command::new("kill").arg("-KILL").arg("--").arg(format!("-{}", self.pgid)).status();
        }
        n
    }

    /// Waits until no process of the group is left (or the time is up). Returns how many remain.
    pub fn wait_gone(&mut self, patience: Duration) -> usize {
        let deadline = Instant::now() + patience;
        loop {
            let n = self.active();
            if n == 0 || Instant::now() >= deadline {
                return n;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Reaps the main process and lets go of the tracking handles.
    pub fn release(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.wait();
        }
        #[cfg(windows)]
        unsafe {
            if self.job != 0 {
                win::CloseHandle(self.job);
                self.job = 0;
            }
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // If the app lets go of a browser that is still running, it is stopped here. (On Windows the
        // job object does the same even if the app is killed.)
        if self.child.is_some() && self.main_alive() {
            self.terminate();
        }
        self.release();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn tracks_a_process_and_its_children_and_stops_only_those() {
        // a shell that starts two sleeping children
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("sleep 30 & sleep 30 & wait");
        let mut g = Group::launch(cmd).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(g.active() >= 3, "shell and two sleeps: {:?}", g.pids());
        // an unrelated process is never counted or touched
        let mut other = Command::new("sleep").arg("30").spawn().unwrap();
        assert!(!g.pids().contains(&other.id()));
        assert!(g.terminate() >= 3);
        assert_eq!(g.wait_gone(Duration::from_secs(5)), 0);
        assert!(matches!(other.try_wait(), Ok(None)), "the unrelated process is still running");
        let _ = other.kill();
        let _ = other.wait();
        g.release();
        assert!(g.peak >= 3);
    }
}
