//! The few OS calls the benchmarks need: processors, caches, memory, disk space and names.

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Cache {
    pub bytes: usize,
    pub shared_by: usize,
}

/// L1 data, L2 and L3 of the CPU this runs on; common sizes where CPUID says nothing.
pub(crate) fn caches() -> [Cache; 3] {
    let mut out = [Cache::default(); 3];
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{__cpuid, __cpuid_count};
        // AMD ("AuthenticAMD") has its own leaf with the same layout as Intel's leaf 4.
        let leaf = if __cpuid(0).ebx == 0x6874_7541 {
            0x8000_001d
        } else {
            4
        };
        for sub in 0..16 {
            let r = __cpuid_count(leaf, sub);
            let (kind, level) = (r.eax & 31, ((r.eax >> 5) & 7) as usize);
            if kind == 0 {
                break;
            }
            if kind == 2 || !(1..=3).contains(&level) {
                continue; // instruction cache
            }
            let ways = (r.ebx >> 22) as usize + 1;
            let partitions = ((r.ebx >> 12) & 0x3ff) as usize + 1;
            let line = (r.ebx & 0xfff) as usize + 1;
            out[level - 1] = Cache {
                bytes: ways * partitions * line * (r.ecx as usize + 1),
                shared_by: ((r.eax >> 14) & 0xfff) as usize + 1,
            };
        }
    }
    for (cache, fallback) in out.iter_mut().zip([32 << 10, 512 << 10, 8 << 20]) {
        if cache.bytes == 0 {
            *cache = Cache {
                bytes: fallback,
                shared_by: 1,
            };
        }
        cache.shared_by = cache.shared_by.clamp(1, cpu_count());
    }
    out
}

pub(crate) fn cpu_name() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
            let bytes: Vec<u8> = (0x8000_0002..=0x8000_0004u32)
                .flat_map(|leaf| {
                    let r = __cpuid(leaf);
                    [r.eax, r.ebx, r.ecx, r.edx]
                })
                .flat_map(u32::to_le_bytes)
                .collect();
            let name = String::from_utf8_lossy(&bytes);
            let name = name.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            if !name.is_empty() {
                return name.into();
            }
        }
    }
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            let line = s.lines().find(|l| l.starts_with("model name"))?;
            Some(line.split_once(':')?.1.trim().to_string())
        })
        .unwrap_or_else(|| "CPU".into())
}

pub(crate) use os::*;

#[cfg(target_os = "linux")]
mod os {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    /// The CPUs this process may use, read once before any thread is pinned.
    fn allowed() -> &'static [usize] {
        static CPUS: OnceLock<Vec<usize>> = OnceLock::new();
        CPUS.get_or_init(|| {
            // SAFETY: cpu_set_t is a plain bit set, filled by the kernel for the size given.
            unsafe {
                let mut set: libc::cpu_set_t = std::mem::zeroed();
                if libc::sched_getaffinity(0, size_of::<libc::cpu_set_t>(), &mut set) != 0 {
                    return Vec::new();
                }
                (0..libc::CPU_SETSIZE as usize)
                    .filter(|&c| libc::CPU_ISSET(c, &set))
                    .collect()
            }
        })
    }

    pub(crate) fn cpu_count() -> usize {
        match allowed().len() {
            0 => std::thread::available_parallelism().map_or(1, |n| n.get()),
            n => n,
        }
    }

    /// Bind the calling thread to the i-th usable CPU. Failure is ignored.
    pub(crate) fn pin(i: usize) {
        let cpus = allowed();
        let Some(&cpu) = cpus.get(i % cpus.len().max(1)) else {
            return;
        };
        // SAFETY: a zeroed cpu_set_t is empty; cpu is below CPU_SETSIZE.
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(cpu, &mut set);
            libc::sched_setaffinity(0, size_of::<libc::cpu_set_t>(), &set);
        }
    }

    /// Applies to the calling thread only.
    pub(crate) fn low_priority() {
        // SAFETY: no pointers involved.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
    }

    pub(crate) fn keep_awake() {}

    pub(crate) fn free_memory() -> u64 {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| {
                let line = s.lines().find(|l| l.starts_with("MemAvailable:"))?;
                line.split_whitespace().nth(1)?.parse::<u64>().ok()
            })
            .map_or(0, |kib| kib * 1024)
    }

    fn statfs(dir: &Path) -> Result<libc::statfs, String> {
        let path = CString::new(dir.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        // SAFETY: path is NUL terminated and s is a plain struct the kernel fills.
        unsafe {
            let mut s: libc::statfs = std::mem::zeroed();
            if libc::statfs(path.as_ptr(), &mut s) != 0 {
                return Err(format!(
                    "{}: {}",
                    dir.display(),
                    std::io::Error::last_os_error()
                ));
            }
            Ok(s)
        }
    }

    pub(crate) fn free_disk(dir: &Path) -> Result<u64, String> {
        let s = statfs(dir)?;
        Ok(s.f_bavail.saturating_mul(s.f_bsize as u64))
    }

    /// True for tmpfs and ramfs, where a disk test would measure memory.
    pub(crate) fn in_memory(dir: &Path) -> bool {
        const RAMFS_MAGIC: i64 = 0x8584_58f6;
        statfs(dir).is_ok_and(|s| s.f_type == libc::TMPFS_MAGIC || s.f_type == RAMFS_MAGIC)
    }

    /// Model of the drive holding `path` (or of `path` itself for a raw drive), else the path.
    pub(crate) fn drive_model(path: &Path) -> String {
        let fallback = || path.display().to_string();
        let Ok(meta) = std::fs::metadata(path) else {
            return fallback();
        };
        let dev = if meta.file_type().is_block_device() {
            meta.rdev()
        } else {
            meta.dev()
        };
        let mut sys = PathBuf::from(format!(
            "/sys/dev/block/{}:{}",
            libc::major(dev),
            libc::minor(dev)
        ));
        // Follow device-mapper and md to the first device underneath.
        for _ in 0..8 {
            match std::fs::read_dir(sys.join("slaves"))
                .ok()
                .and_then(|mut d| d.next()?.ok())
            {
                Some(entry) => sys = entry.path(),
                None => break,
            }
        }
        // A partition has no model of its own; its parent directory is the drive.
        ["device/model", "../device/model"]
            .iter()
            .filter_map(|p| std::fs::read_to_string(sys.join(p)).ok())
            .map(|m| m.trim().to_string())
            .find(|m| !m.is_empty())
            .unwrap_or_else(fallback)
    }
}

#[cfg(windows)]
mod os {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumePathNameW};
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceProperty, IOCTL_STORAGE_QUERY_PROPERTY,
        STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
    };
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GlobalMemoryStatusEx, GROUP_AFFINITY, MEMORYSTATUSEX,
    };
    use windows_sys::Win32::System::Threading::{
        GetActiveProcessorCount, GetActiveProcessorGroupCount, GetCurrentThread,
        SetThreadGroupAffinity, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    fn group_sizes() -> impl Iterator<Item = (u16, usize)> {
        // SAFETY: plain queries without pointers.
        unsafe {
            (0..GetActiveProcessorGroupCount()).map(|g| (g, GetActiveProcessorCount(g) as usize))
        }
    }

    /// All processor groups; available_parallelism sees only one group of 64.
    pub(crate) fn cpu_count() -> usize {
        group_sizes().map(|(_, n)| n).sum::<usize>().max(1)
    }

    pub(crate) fn pin(i: usize) {
        let mut left = i % cpu_count();
        for (group, n) in group_sizes() {
            if left < n {
                let affinity = GROUP_AFFINITY {
                    Mask: 1 << left,
                    Group: group,
                    Reserved: [0; 3],
                };
                // SAFETY: affinity is a valid struct for the duration of the call.
                unsafe { SetThreadGroupAffinity(GetCurrentThread(), &affinity, null_mut()) };
                return;
            }
            left -= n;
        }
    }

    pub(crate) fn low_priority() {
        // SAFETY: the pseudo handle of the current thread is always valid.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }

    /// Lasts as long as the calling thread.
    pub(crate) fn keep_awake() {
        // SAFETY: no pointers involved.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    }

    pub(crate) fn free_memory() -> u64 {
        // SAFETY: the struct is zeroed and its length field set as the call requires.
        unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut status) == 0 {
                return 0;
            }
            status.ullAvailPhys
        }
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub(crate) fn free_disk(dir: &Path) -> Result<u64, String> {
        let mut free = 0u64;
        // SAFETY: the path is NUL terminated; unused outputs may be null.
        let ok =
            unsafe { GetDiskFreeSpaceExW(wide(dir).as_ptr(), &mut free, null_mut(), null_mut()) };
        if ok == 0 {
            return Err(format!(
                "{}: {}",
                dir.display(),
                std::io::Error::last_os_error()
            ));
        }
        Ok(free)
    }

    pub(crate) fn in_memory(_dir: &Path) -> bool {
        false
    }

    /// Model of the drive holding `path` (or of `path` itself for a raw drive), else the path.
    pub(crate) fn drive_model(path: &Path) -> String {
        query_model(path).unwrap_or_else(|| path.display().to_string())
    }

    fn query_model(path: &Path) -> Option<String> {
        let mut device = path.to_str()?.to_string();
        if !device.starts_with(r"\\.\") {
            let mut root = [0u16; 261];
            // SAFETY: the path is NUL terminated and the buffer length is passed.
            if unsafe { GetVolumePathNameW(wide(path).as_ptr(), root.as_mut_ptr(), 261) } == 0 {
                return None;
            }
            let len = root.iter().position(|&c| c == 0)?;
            let root = String::from_utf16_lossy(&root[..len]);
            device = format!(r"\\.\{}", root.trim_end_matches('\\'));
        }
        // No access rights requested, so no administrator needed.
        let file = std::fs::OpenOptions::new()
            .access_mode(0)
            .open(device)
            .ok()?;
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut out = [0u8; 1024];
        let mut len = 0u32;
        // SAFETY: input and output buffers are valid for the sizes passed.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle() as _,
                IOCTL_STORAGE_QUERY_PROPERTY,
                (&raw const query).cast(),
                size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                out.as_mut_ptr().cast(),
                out.len() as u32,
                &mut len,
                null_mut(),
            )
        };
        let len = (len as usize).min(out.len());
        if ok == 0 || len < size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
            return None;
        }
        // SAFETY: at least a whole descriptor was returned; it may be unaligned in a byte buffer.
        let d: STORAGE_DEVICE_DESCRIPTOR = unsafe { std::ptr::read_unaligned(out.as_ptr().cast()) };
        let text = |offset: u32| {
            let bytes = out[..len].get(offset as usize..).filter(|_| offset != 0)?;
            let end = bytes.iter().position(|&b| b == 0)?;
            Some(String::from_utf8_lossy(&bytes[..end]).trim().to_string())
        };
        let name = [text(d.VendorIdOffset), text(d.ProductIdOffset)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        Some(name.trim().to_string()).filter(|n| !n.is_empty())
    }
}
