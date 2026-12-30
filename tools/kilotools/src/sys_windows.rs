use super::{Core, Stats};
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null_mut, read_unaligned};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, RelationProcessorCore,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetProcessHandleCount, GetProcessTimes, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_TERMINATE,
    SetProcessAffinityMask, SetThreadAffinityMask, TerminateProcess,
};

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a valid handle owned by this value.
        unsafe { CloseHandle(self.0) };
    }
}

fn open(pid: u32, access: u32) -> Option<Handle> {
    // SAFETY: no pointers involved; a null result is handled.
    let h = unsafe { OpenProcess(access, 0, pid) };
    (!h.is_null()).then_some(Handle(h))
}

fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

/// (creation, kernel, user) in 100 ns units.
fn times(h: &Handle) -> Option<(u64, u64, u64)> {
    // SAFETY: FILETIME is plain data and the pointers outlive the call.
    unsafe {
        let (mut created, mut exited, mut kernel, mut user) =
            (zeroed(), zeroed(), zeroed(), zeroed());
        let ok = GetProcessTimes(h.0, &mut created, &mut exited, &mut kernel, &mut user);
        (ok != 0).then(|| (ticks(created), ticks(kernel), ticks(user)))
    }
}

/// (pid, parent pid, threads) of every process.
fn processes() -> Vec<(u32, u32, u32)> {
    let mut out = Vec::new();
    // SAFETY: the entry has its size set as the API requires and outlives the calls.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let snap = Handle(snap);
        let mut e: PROCESSENTRY32W = zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap.0, &mut e);
        while more != 0 {
            out.push((e.th32ProcessID, e.th32ParentProcessID, e.cntThreads));
            more = Process32NextW(snap.0, &mut e);
        }
    }
    out
}

pub fn descendants(pid: u32) -> Vec<u32> {
    let created = |pid| times(&open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?).map(|t| t.0);
    let all = processes();
    let mut found = Vec::new();
    let mut queue = vec![pid];
    while let Some(parent) = queue.pop() {
        let Some(parent_created) = created(parent) else {
            continue;
        };
        for &(p, pp, _) in &all {
            // Windows reuses process IDs: a "child" older than its parent belongs to an
            // earlier process that had the same ID.
            if pp == parent
                && p != parent
                && !found.contains(&p)
                && created(p).is_some_and(|c| c >= parent_created)
            {
                found.push(p);
                queue.push(p);
            }
        }
    }
    found
}

pub fn stats(pid: u32) -> Option<Stats> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let threads = processes().iter().find(|p| p.0 == pid)?.2;
    let (_, kernel, user) = times(&h)?;
    // SAFETY: plain data structures with the size the API is told.
    let (rss, handles) = unsafe {
        let mut mem: PROCESS_MEMORY_COUNTERS = zeroed();
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        mem.cb = size;
        if K32GetProcessMemoryInfo(h.0, &mut mem, size) == 0 {
            return None;
        }
        let mut handles = 0;
        GetProcessHandleCount(h.0, &mut handles);
        (mem.WorkingSetSize as u64, handles)
    };
    Some(Stats {
        user_s: user as f64 / 1e7,
        kernel_s: kernel as f64 / 1e7,
        rss,
        threads,
        handles,
    })
}

pub fn kill(pid: u32) {
    if let Some(h) = open(pid, PROCESS_TERMINATE) {
        // SAFETY: a valid handle with terminate access.
        unsafe { TerminateProcess(h.0, 1) };
    }
}

/// Affinity masks cover one group of 64 CPUs.
fn mask(cpus: &[usize]) -> io::Result<usize> {
    cpus.iter().try_fold(0usize, |m, &c| {
        let bit = u32::try_from(c).ok().and_then(|c| 1usize.checked_shl(c));
        bit.map(|b| m | b)
            .ok_or_else(|| io::Error::other(format!("cannot pin to CPU {c}")))
    })
}

pub fn pin_process(pid: u32, cpus: &[usize]) -> io::Result<()> {
    let mask = mask(cpus)?;
    let access = PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION;
    let h = open(pid, access).ok_or_else(io::Error::last_os_error)?;
    // SAFETY: a valid handle with the access the call needs.
    if unsafe { SetProcessAffinityMask(h.0, mask) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn pin_thread(cpus: &[usize]) -> io::Result<()> {
    let mask = mask(cpus)?;
    // SAFETY: the pseudo handle of the current thread is always valid.
    if unsafe { SetThreadAffinityMask(GetCurrentThread(), mask) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn cores() -> Vec<Core> {
    let mut size = 0u32;
    // SAFETY: the first call only asks for the size.
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, null_mut(), &mut size) };
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    // SAFETY: the buffer is 8-byte aligned and at least `size` bytes long.
    let ok = unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, buf.as_mut_ptr().cast(), &mut size)
    };
    let mut out = Vec::new();
    if ok == 0 {
        return out;
    }
    // Records of varying size: u32 relation, u32 size, then PROCESSOR_RELATIONSHIP: u8
    // flags, u8 efficiency class, 20 reserved bytes, u16 group count, and per group a
    // 16-byte GROUP_AFFINITY that starts with a u64 mask and a u16 group number.
    let base = buf.as_ptr().cast::<u8>();
    let end = (size as usize).min(buf.len() * 8);
    let mut at = 0;
    while at + 48 <= end {
        // SAFETY: every read is checked against the end of the buffer.
        unsafe {
            let rec = read_unaligned(base.add(at + 4).cast::<u32>()) as usize;
            if rec < 48 || at + rec > end {
                break;
            }
            let class = *base.add(at + 9) as u32;
            let groups = read_unaligned(base.add(at + 30).cast::<u16>()) as usize;
            let mut logical = Vec::new();
            for g in 0..groups.min((rec - 32) / 16) {
                let p = base.add(at + 32 + 16 * g);
                let mask = read_unaligned(p.cast::<u64>());
                let group = read_unaligned(p.add(8).cast::<u16>()) as usize;
                logical.extend(
                    (0..64)
                        .filter(|b| mask >> b & 1 == 1)
                        .map(|b| group * 64 + b),
                );
            }
            out.push(Core { class, logical });
            at += rec;
        }
    }
    out
}
