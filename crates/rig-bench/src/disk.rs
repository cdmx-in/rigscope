//! Disk benchmarks on a temporary file, read-only raw drive tests and the surface scan.
//!
//! Data safety: `TempFile` is the only thing in this crate that writes to storage. It only
//! ever creates a new file, and never opens an existing file or a device.
use crate::run::{prng, AlignedBuf, MIB};
use crate::{bench, sys, Bench, Group, Measured, Options, ScanProgress};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const fn disk(id: &'static str, name: &'static str) -> Bench {
    bench(id, name, Group::Disk, "MB/s")
}

pub(crate) const BENCHES: &[Bench] = &[
    disk("disk-seq1m-q8t1-read", "Sequential 1 MiB Q8T1 read"),
    disk("disk-seq1m-q8t1-write", "Sequential 1 MiB Q8T1 write"),
    disk("disk-seq1m-q1t1-read", "Sequential 1 MiB Q1T1 read"),
    disk("disk-seq1m-q1t1-write", "Sequential 1 MiB Q1T1 write"),
    disk("disk-rnd4k-q32t1-read", "Random 4 KiB Q32T1 read"),
    disk("disk-rnd4k-q32t1-write", "Random 4 KiB Q32T1 write"),
    disk("disk-rnd4k-q1t1-read", "Random 4 KiB Q1T1 read"),
    disk("disk-rnd4k-q1t1-write", "Random 4 KiB Q1T1 write"),
    disk("disk-buffered-read", "Buffered read (drive cache)"),
    disk("drive-linear", "Drive linear read"),
    Bench {
        higher_is_better: false,
        ..bench("drive-access", "Drive access time", Group::Disk, "ms")
    },
];

/// A new file that disappears when dropped, also when the process is killed: Linux unlinks
/// it right after creating it, Windows opens it delete-on-close. No handler or hook needed.
pub(crate) struct TempFile {
    pub file: File,
    pub bytes: u64,
}

impl TempFile {
    pub fn create(dir: &Path, mib: u64) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!("rigscope-{}-{nanos}.tmp", std::process::id());
        Self::create_named(dir, &name, mib)
    }

    pub(crate) fn create_named(dir: &Path, name: &str, mib: u64) -> Result<Self, String> {
        let shown = dir.display();
        if dir
            .to_string_lossy()
            .replace('/', "\\")
            .starts_with(r"\\.\")
        {
            return Err(format!("{shown} is a device, not a folder"));
        }
        if !std::fs::metadata(dir).is_ok_and(|m| m.is_dir()) {
            return Err(format!("{shown} is not a folder"));
        }
        if sys::in_memory(dir) {
            return Err(format!("{shown} is in memory, choose a folder on a disk"));
        }
        let bytes = mib
            .checked_mul(MIB as u64)
            .filter(|&b| b > 0)
            .ok_or("the test file size must be at least 1 MiB")?;
        let free = sys::free_disk(dir)?;
        if bytes.saturating_add(512 * MIB as u64) > free {
            return Err(format!(
                "not enough space in {shown}: {mib} MiB and 512 MiB to spare needed, {} MiB free",
                free / MIB as u64
            ));
        }

        let path = dir.join(name);
        let mut options = OpenOptions::new();
        // create_new: an existing file is never opened or overwritten.
        options.read(true).write(true).create_new(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_DIRECT);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING,
            };
            options.custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_DELETE_ON_CLOSE);
        }
        let file = options.open(&path).map_err(|e| {
            #[cfg(target_os = "linux")]
            if e.raw_os_error() == Some(libc::EINVAL) {
                // Linux creates the file before refusing O_DIRECT. An existing file would have
                // failed with "exists" instead, so this one is ours. No buffered fallback:
                // it would measure memory.
                let _ = std::fs::remove_file(&path);
                return format!("the file system of {shown} does not support direct I/O");
            }
            format!("cannot create a test file in {shown}: {e}")
        })?;
        #[cfg(target_os = "linux")]
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { file, bytes })
    }

    /// Writes the file once with incompressible data: an unwritten or zero range is answered
    /// without touching the flash. A slow drive stops after 20 s; `bytes` is the size reached.
    pub fn prepare(&mut self, cancel: &AtomicBool) -> Result<(), String> {
        let block = if self.bytes.is_multiple_of(8 * MIB as u64) {
            8 * MIB
        } else {
            MIB
        };
        let blocks = self.bytes / block as u64;
        let start = Instant::now();
        let mut written = 0;
        let mut next = |buffer: &mut [u64]| {
            let slow = start.elapsed() > Duration::from_secs(20)
                && written * block as u64 >= 64 * MIB as u64;
            if written == blocks || slow || cancel.load(Relaxed) {
                return None;
            }
            stamp(buffer, written);
            written += 1;
            Some((written - 1) * block as u64)
        };
        queue(&self.file, 1, block, true, &mut next, &mut |_, r| {
            r.map(drop)
        })
        .and_then(|_| self.file.sync_all())
        .map_err(|e| format!("cannot write the test file: {e}"))?;
        if cancel.load(Relaxed) {
            return Err("cancelled".into());
        }
        self.bytes = written * block as u64;
        Ok(())
    }
}

/// Changes one word in every 4 KiB, so no two requests carry the same data.
fn stamp(buffer: &mut [u64], request: u64) {
    for (i, page) in buffer.chunks_mut(512).enumerate() {
        page[0] = prng((request << 16) | i as u64);
    }
}

/// Sees one finished request: its offset and, unless it failed, its buffer.
type Done<'a> = dyn FnMut(u64, io::Result<&mut [u64]>) -> io::Result<()> + 'a;

/// Keeps `depth` requests of `block` bytes in flight from this one thread and returns how many
/// finished. `next` fills a free buffer (it starts out holding random data) and returns its
/// offset, or None to submit no more. `done` sees every finished request; its error ends the
/// queue. On every way out, the requests still in flight are waited for.
pub(crate) fn queue(
    file: &File,
    depth: usize,
    block: usize,
    write: bool,
    next: &mut dyn FnMut(&mut [u64]) -> Option<u64>,
    done: &mut Done<'_>,
) -> io::Result<u64> {
    let mut ring = Ring::new(file, depth, block)?;
    for slot in 0..depth {
        for (i, word) in ring.buffer(slot).iter_mut().enumerate() {
            *word = prng(((slot as u64) << 32) | i as u64);
        }
    }
    let mut offsets = vec![0; depth];
    let mut free: Vec<usize> = (0..depth).rev().collect();
    let mut finished = Vec::with_capacity(depth);
    let (mut in_flight, mut count) = (0, 0);
    loop {
        for slot in free.drain(..) {
            if let Some(offset) = next(ring.buffer(slot)) {
                offsets[slot] = offset;
                ring.submit(slot, offset, write)?;
                in_flight += 1;
            }
        }
        if in_flight == 0 {
            return Ok(count);
        }
        ring.wait(&mut finished)?;
        for (slot, result) in finished.drain(..) {
            in_flight -= 1;
            count += 1;
            done(offsets[slot], result.map(|()| ring.buffer(slot)))?;
            free.push(slot);
        }
    }
}

fn short(bytes: i64) -> io::Error {
    io::Error::other(format!("short transfer of {bytes} bytes"))
}

/// Linux native AIO. Not io_uring: it is disabled on many hosts.
#[cfg(target_os = "linux")]
struct Ring {
    context: libc::c_ulong,
    fd: std::os::fd::RawFd,
    /// Only owns the memory: it is reached through `base`, one slot at a time, because the
    /// kernel writes the other slots meanwhile.
    _data: AlignedBuf,
    base: *mut u64,
    block: usize,
    events: Vec<IoEvent>,
}

#[cfg(target_os = "linux")]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IoEvent {
    data: u64,
    obj: u64,
    res: i64,
    res2: i64,
}

#[cfg(target_os = "linux")]
impl Ring {
    fn new(file: &File, depth: usize, block: usize) -> io::Result<Self> {
        use std::os::fd::AsRawFd;
        let mut data = AlignedBuf::new(depth * block).map_err(io::Error::other)?;
        let mut context: libc::c_ulong = 0;
        // SAFETY: context is a valid, zeroed out-pointer.
        if unsafe { libc::syscall(libc::SYS_io_setup, depth as libc::c_long, &mut context) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            context,
            fd: file.as_raw_fd(),
            base: data.as_mut_ptr(),
            _data: data,
            block,
            events: vec![IoEvent::default(); depth],
        })
    }

    fn buffer(&mut self, slot: usize) -> &mut [u64] {
        let words = self.block / 8;
        // SAFETY: slot < depth, and the queue only asks for slots that are not in flight.
        unsafe { std::slice::from_raw_parts_mut(self.base.add(slot * words), words) }
    }

    fn submit(&mut self, slot: usize, offset: u64, write: bool) -> io::Result<()> {
        // SAFETY: iocb is plain data; the kernel copies it during io_submit. The buffer lives
        // until Drop, which waits for the request.
        unsafe {
            let mut cb: libc::iocb = std::mem::zeroed();
            cb.aio_data = slot as u64;
            cb.aio_lio_opcode = u16::from(write); // IOCB_CMD_PREAD, IOCB_CMD_PWRITE
            cb.aio_fildes = self.fd as u32;
            cb.aio_buf = self.buffer(slot).as_mut_ptr().expose_provenance() as u64;
            cb.aio_nbytes = self.block as u64;
            cb.aio_offset = offset as i64;
            let mut list = [&raw mut cb];
            let one: libc::c_long = 1;
            if libc::syscall(libc::SYS_io_submit, self.context, one, list.as_mut_ptr()) != 1 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Blocks until at least one request is finished.
    fn wait(&mut self, finished: &mut Vec<(usize, io::Result<()>)>) -> io::Result<()> {
        let count = loop {
            let one: libc::c_long = 1;
            // SAFETY: events has room for the maximum asked for.
            let n = unsafe {
                libc::syscall(
                    libc::SYS_io_getevents,
                    self.context,
                    one,
                    self.events.len() as libc::c_long,
                    self.events.as_mut_ptr(),
                    std::ptr::null_mut::<libc::timespec>(),
                )
            };
            if n > 0 {
                break n as usize;
            }
            let error = io::Error::last_os_error();
            if n < 0 && error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        };
        for event in &self.events[..count] {
            let result = match event.res {
                n if n == self.block as i64 => Ok(()),
                n if n < 0 => Err(io::Error::from_raw_os_error(-n as i32)),
                n => Err(short(n)),
            };
            finished.push((event.data as usize, result));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
impl Drop for Ring {
    fn drop(&mut self) {
        // SAFETY: io_destroy returns only after every request of the context has completed,
        // so the buffers are free to go afterwards.
        unsafe { libc::syscall(libc::SYS_io_destroy, self.context) };
    }
}

/// An I/O completion port on a second, overlapped handle of the same file.
#[cfg(windows)]
struct Ring {
    file: windows_sys::Win32::Foundation::HANDLE,
    port: windows_sys::Win32::Foundation::HANDLE,
    data: std::mem::ManuallyDrop<AlignedBuf>,
    base: *mut u64,
    requests: std::mem::ManuallyDrop<Vec<windows_sys::Win32::System::IO::OVERLAPPED>>,
    /// The kernel writes the requests in flight, so they are only reached through this.
    first_request: *mut windows_sys::Win32::System::IO::OVERLAPPED,
    entries: Vec<windows_sys::Win32::System::IO::OVERLAPPED_ENTRY>,
    block: usize,
    in_flight: usize,
}

#[cfg(windows)]
impl Ring {
    fn new(file: &File, depth: usize, block: usize) -> io::Result<Self> {
        use std::mem::{zeroed, ManuallyDrop};
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{
            CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            ReOpenFile, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        use windows_sys::Win32::System::IO::CreateIoCompletionPort;

        let mut data = AlignedBuf::new(depth * block).map_err(io::Error::other)?;
        // SAFETY: the handle is open; ReOpenFile never resolves a path, so it cannot reach
        // any other file.
        let handle = unsafe {
            ReOpenFile(
                file.as_raw_handle() as _,
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                FILE_FLAG_NO_BUFFERING | FILE_FLAG_OVERLAPPED,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: handle was opened for overlapped I/O.
        let port = unsafe { CreateIoCompletionPort(handle, std::ptr::null_mut(), 0, 1) };
        if port.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: handle is ours and not used again.
            unsafe { CloseHandle(handle) };
            return Err(error);
        }
        // SAFETY: both structures are plain data that the kernel fills.
        let (mut requests, entries): (Vec<_>, _) = unsafe {
            (
                (0..depth).map(|_| zeroed()).collect(),
                (0..depth).map(|_| zeroed()).collect(),
            )
        };
        Ok(Self {
            file: handle,
            port,
            base: data.as_mut_ptr(),
            data: ManuallyDrop::new(data),
            first_request: requests.as_mut_ptr(),
            requests: ManuallyDrop::new(requests),
            entries,
            block,
            in_flight: 0,
        })
    }

    fn buffer(&mut self, slot: usize) -> &mut [u64] {
        let words = self.block / 8;
        // SAFETY: slot < depth, and the queue only asks for slots that are not in flight.
        unsafe { std::slice::from_raw_parts_mut(self.base.add(slot * words), words) }
    }

    fn submit(&mut self, slot: usize, offset: u64, write: bool) -> io::Result<()> {
        use windows_sys::Win32::Foundation::ERROR_IO_PENDING;
        use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
        let (file, length) = (self.file, self.block as u32);
        let buffer = self.buffer(slot).as_mut_ptr().cast::<u8>();
        // SAFETY: slot < depth and not in flight. The OVERLAPPED and the buffer stay put until
        // the completion is dequeued; Drop waits for that.
        let ok = unsafe {
            let request = self.first_request.add(slot);
            request.write(std::mem::zeroed());
            (*request).Anonymous.Anonymous.Offset = offset as u32;
            (*request).Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
            if write {
                WriteFile(file, buffer, length, std::ptr::null_mut(), request)
            } else {
                ReadFile(file, buffer, length, std::ptr::null_mut(), request)
            }
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        self.in_flight += 1;
        Ok(())
    }

    fn wait(&mut self, finished: &mut Vec<(usize, io::Result<()>)>) -> io::Result<()> {
        use windows_sys::Win32::System::Threading::INFINITE;
        use windows_sys::Win32::System::IO::{GetOverlappedResult, GetQueuedCompletionStatusEx};
        let mut count = 0;
        // SAFETY: entries has room for the number passed.
        let ok = unsafe {
            GetQueuedCompletionStatusEx(
                self.port,
                self.entries.as_mut_ptr(),
                self.entries.len() as u32,
                &mut count,
                INFINITE,
                0,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        for entry in &self.entries[..count as usize] {
            let slot = (entry.lpOverlapped.addr() - self.first_request.addr())
                / size_of::<windows_sys::Win32::System::IO::OVERLAPPED>();
            let mut bytes = 0;
            // SAFETY: this request has completed.
            let ok = unsafe { GetOverlappedResult(self.file, entry.lpOverlapped, &mut bytes, 0) };
            let result = if ok == 0 {
                Err(io::Error::last_os_error())
            } else if bytes as usize != self.block {
                Err(short(bytes.into()))
            } else {
                Ok(())
            };
            self.in_flight -= 1;
            finished.push((slot, result));
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for Ring {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::IO::CancelIoEx;
        if self.in_flight > 0 {
            // SAFETY: cancels only the requests of our own handle.
            unsafe { CancelIoEx(self.file, std::ptr::null()) };
        }
        let mut finished = Vec::new();
        while self.in_flight > 0 {
            if self.wait(&mut finished).is_err() {
                break;
            }
        }
        // SAFETY: the handles are ours. Buffers are freed only when the kernel is done with
        // them; if waiting failed they are leaked instead.
        unsafe {
            if self.in_flight == 0 {
                std::mem::ManuallyDrop::drop(&mut self.data);
                std::mem::ManuallyDrop::drop(&mut self.requests);
            }
            CloseHandle(self.port);
            CloseHandle(self.file);
        }
    }
}

pub(crate) fn run(id: &str, o: &Options, cancel: &AtomicBool) -> Measured {
    let (block, depth, random, write) = match id {
        "drive-linear" | "drive-access" => return drive(id, o, cancel),
        "disk-buffered-read" => (MIB, 1, false, false),
        _ => {
            let mut parts = id.split('-').skip(1);
            let random = parts.next() == Some("rnd4k");
            let depth = match parts.next() {
                Some("q8t1") => 8,
                Some("q32t1") => 32,
                _ => 1,
            };
            (
                if random { 4096 } else { MIB },
                depth,
                random,
                parts.next() == Some("write"),
            )
        }
    };
    let device = sys::drive_model(&o.disk_dir);
    let mut temp = TempFile::create(&o.disk_dir, o.disk_mib)?;
    temp.prepare(cancel)?;

    let blocks = temp.bytes / block as u64;
    let time = Duration::from_secs_f64(o.seconds);
    let buffered = id == "disk-buffered-read";
    let start = Instant::now();
    let mut issued = 0;
    let mut next = |buffer: &mut [u64]| {
        if cancel.load(Relaxed) || (issued > 0 && start.elapsed() >= time) {
            return None;
        }
        if write {
            stamp(buffer, issued);
        }
        let index = match (buffered, random) {
            (true, _) => 0,
            (_, true) => prng(issued) % blocks,
            (_, false) => issued % blocks,
        };
        issued += 1;
        Some(index * block as u64)
    };
    let done = queue(&temp.file, depth, block, write, &mut next, &mut |_, r| {
        r.map(drop)
    })
    .and_then(|ops| {
        if write {
            temp.file.sync_all()?;
        }
        Ok(ops)
    })
    .map_err(|e| format!("disk I/O failed: {e}"))?;
    let seconds = start.elapsed().as_secs_f64();
    if cancel.load(Relaxed) {
        return Err("cancelled".into());
    }
    let mut detail = format!(
        "{}, {} MiB test file",
        o.disk_dir.display(),
        temp.bytes / MIB as u64
    );
    if random {
        // Little's law: with `depth` always in flight, this is the time one request takes.
        let iops = done as f64 / seconds;
        detail += &format!(
            ", {iops:.0} IOPS, {:.1} us average",
            depth as f64 / iops * 1e6
        );
    }
    Ok(((done * block as u64) as f64 / 1e6 / seconds, device, detail))
}

/// Read-only tests across a whole raw drive.
fn drive(id: &str, o: &Options, cancel: &AtomicBool) -> Measured {
    const SPAN: u64 = 8 * MIB as u64;
    let path = o.drive.as_deref().ok_or("choose a drive")?;
    let (file, size, _) = open_read_only(path)?;
    if size < SPAN {
        return Err(format!("{} is smaller than 8 MiB", path.display()));
    }
    let mut buffer = AlignedBuf::new(MIB)?;
    let buffer: &mut [u8] = bytemuck::cast_slice_mut(&mut buffer);
    // Time to read `length` bytes (one request) at `offset`, in seconds.
    let mut timed = |offset: u64, length: usize| -> Result<f64, String> {
        if cancel.load(Relaxed) {
            return Err("cancelled".into());
        }
        let start = Instant::now();
        let got = read_at(&file, &mut buffer[..length], offset)
            .map_err(|e| format!("read error at byte {offset}: {e}"))?;
        // A short read would be counted as a full one and overstate the speed.
        if got != length {
            return Err(format!(
                "only {got} of {length} bytes readable at byte {offset}"
            ));
        }
        Ok(start.elapsed().as_secs_f64())
    };
    let device = sys::drive_model(path);
    if id == "drive-linear" {
        let (mut total, mut low, mut high) = (0.0, f64::MAX, 0.0f64);
        for i in 0..64 {
            let at = (size - SPAN) * i / 63 / MIB as u64 * MIB as u64;
            let mut seconds = 0.0;
            for block in 0..8 {
                seconds += timed(at + block * MIB as u64, MIB)?;
            }
            let speed = SPAN as f64 / 1e6 / seconds;
            total += speed;
            low = low.min(speed);
            high = high.max(speed);
        }
        let detail = format!("min {low:.0}, max {high:.0} MB/s at 64 positions");
        return Ok((total / 64.0, device, detail));
    }
    let start = Instant::now();
    let (mut total, mut worst, mut reads) = (0.0, 0.0f64, 0u64);
    while reads == 0 || start.elapsed().as_secs_f64() < o.seconds {
        let seconds = timed(prng(reads) % (size / 4096) * 4096, 4096)?;
        total += seconds;
        worst = worst.max(seconds);
        reads += 1;
    }
    let detail = format!("max {:.2} ms over {reads} reads of 4 KiB", worst * 1e3);
    Ok((total / reads as f64 * 1e3, device, detail))
}

// --- read-only code: nothing from here to the end marker may modify anything ---

/// Opens a file or raw drive for reading only: (handle, size, is a drive).
fn open_read_only(path: &Path) -> Result<(File, u64, bool), String> {
    let explain = |e: io::Error| {
        let hint = if e.kind() == io::ErrorKind::PermissionDenied {
            ": run as administrator/root"
        } else {
            ""
        };
        format!("cannot read {}: {e}{hint}", path.display())
    };
    let mut options = OpenOptions::new();
    options.read(true);

    #[cfg(target_os = "linux")]
    let (file, size, device) = {
        use std::io::{Seek, SeekFrom};
        use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
        let meta = std::fs::metadata(path).map_err(explain)?;
        let device = meta.file_type().is_block_device();
        // Anything else is refused: opening a pipe would block forever.
        if !device && !meta.is_file() {
            return Err(format!("{} is not a file or a drive", path.display()));
        }
        options.custom_flags(libc::O_DIRECT);
        let mut file = match options.open(path) {
            Err(e) if !device && e.raw_os_error() == Some(libc::EINVAL) => {
                options.custom_flags(0).open(path)
            }
            other => other,
        }
        .map_err(explain)?;
        let size = if device {
            file.seek(SeekFrom::End(0)).map_err(explain)?
        } else {
            meta.len()
        };
        (file, size, device)
    };

    #[cfg(windows)]
    let (file, size, device) = {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING;
        use windows_sys::Win32::System::Ioctl::{
            FSCTL_ALLOW_EXTENDED_DASD_IO, IOCTL_DISK_GET_LENGTH_INFO,
        };
        use windows_sys::Win32::System::IO::DeviceIoControl;
        let device = path
            .to_string_lossy()
            .replace('/', "\\")
            .starts_with(r"\\.\");
        options.custom_flags(FILE_FLAG_NO_BUFFERING);
        let file = options.open(path).map_err(explain)?;
        let size = if device {
            let (mut length, mut returned) = (0i64, 0u32);
            // SAFETY: the output buffer is an i64, the size GET_LENGTH_INFORMATION has.
            let ok = unsafe {
                DeviceIoControl(
                    file.as_raw_handle() as _,
                    IOCTL_DISK_GET_LENGTH_INFO,
                    null(),
                    0,
                    (&raw mut length).cast(),
                    8,
                    &mut returned,
                    null_mut(),
                )
            };
            if ok == 0 {
                return Err(explain(io::Error::last_os_error()));
            }
            // Without this the last sectors of a volume look bad. Drives refuse it: ignored.
            // SAFETY: a control code without buffers.
            unsafe {
                DeviceIoControl(
                    file.as_raw_handle() as _,
                    FSCTL_ALLOW_EXTENDED_DASD_IO,
                    null(),
                    0,
                    null_mut(),
                    0,
                    &mut returned,
                    null_mut(),
                );
            }
            length.max(0) as u64
        } else {
            file.metadata().map_err(explain)?.len()
        };
        (file, size, device)
    };

    if size == 0 {
        return Err(format!("{} is empty", path.display()));
    }
    Ok((file, size, device))
}

fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_at(file, buffer, offset);
    #[cfg(windows)]
    return std::os::windows::fs::FileExt::seek_read(file, buffer, offset);
}

/// The errors a drive gives once it is unplugged or has dropped off the bus.
fn device_gone(error: &io::Error) -> bool {
    #[cfg(unix)]
    return matches!(error.raw_os_error(), Some(libc::ENODEV | libc::ENXIO));
    #[cfg(windows)]
    return matches!(error.raw_os_error(), Some(21 | 55 | 433 | 1167));
}

/// Read every block of a file or raw drive. Never writes.
pub fn surface_scan(
    path: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&ScanProgress),
) -> Result<ScanProgress, String> {
    let (file, total, device) = open_read_only(path)?;
    let mut buffer = AlignedBuf::new(MIB)?;
    let buffer: &mut [u8] = bytemuck::cast_slice_mut(&mut buffer);
    let mut scan = ScanProgress {
        total_bytes: total,
        ..Default::default()
    };
    let mut reported = (Instant::now(), 0);
    while scan.done_bytes < total && !cancel.load(Relaxed) {
        let offset = scan.done_bytes;
        let expected = (total - offset).min(MIB as u64) as usize;
        // A drive takes the remaining length; a file needs the whole aligned block.
        let request = if device { expected } else { MIB };
        let (mut got, mut bad) = (0, false);
        while got < expected && !bad {
            match read_at(&file, &mut buffer[got..request], offset + got as u64) {
                Ok(0) => bad = true,
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if device_gone(&e) => {
                    return Err(format!("the drive disappeared at byte {offset}: {e}"));
                }
                // No sector by sector retry: a failing disk takes seconds per attempt.
                Err(_) => bad = true,
            }
        }
        scan.done_bytes += expected as u64;
        if bad {
            scan.bad_offsets.push(offset);
            if scan.bad_offsets.len() > 100_000 {
                return Err("more than 100000 unreadable blocks, giving up".into());
            }
        }
        if bad || scan.done_bytes == total || reported.0.elapsed() >= Duration::from_millis(100) {
            let seconds = reported.0.elapsed().as_secs_f64().max(1e-9);
            scan.mib_per_s = (scan.done_bytes - reported.1) as f64 / MIB as f64 / seconds;
            progress(&scan);
            reported = (Instant::now(), scan.done_bytes);
        }
    }
    if reported.1 != scan.done_bytes || scan.done_bytes == 0 {
        progress(&scan);
    }
    Ok(scan)
}

// --- end of read-only code ---
