//! Drive list and SMART transport.
//!
//! Only read-only commands are ever sent: NVMe Get Log Page 2, SMART READ DATA, SMART READ THRESHOLDS and
//! CHECK POWER MODE. Never add self-tests, SMART enable, format, or vendor commands here.
use crate::sensors::reading;
use crate::smart::{self, Health};
use crate::util::{dedupe, row, size, Out, NEEDS_ADMIN};
use rig_core::{Reading, ReadingKind};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct Drive {
    /// Model, made unique.
    pub name: String,
    pub model: String,
    pub bus: &'static str,
    pub media: &'static str,
    pub size: u64,
    pub link: String,
    pub path: String,
    pub firmware: String,
    pub serial: String,
    pub rpm: String,
    /// Windows: MSFT_PhysicalDisk.HealthStatus, readable without administrator.
    pub os_health: Option<u64>,
}

#[derive(Debug)]
pub enum Fail {
    Admin,
    Other(String),
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::PermissionDenied => Self::Admin,
            _ => Self::Other(e.to_string()),
        }
    }
}

/// The same order everywhere: drive row N is `disk/temp/N`.
pub fn list() -> Vec<Drive> {
    let mut drives = os::list();
    for d in &mut drives {
        if d.model.is_empty() {
            d.model = d.path.clone();
        }
        d.name = d.model.clone();
    }
    dedupe(drives.iter_mut().map(|d| &mut d.name));
    drives
}

/// ATA command block for SAT "ATA PASS-THROUGH(16)": SMART data (D0), thresholds (D1) or CHECK POWER MODE (E5).
fn cdb(command: u8, feature: u8) -> [u8; 16] {
    match command {
        // Non-data, CK_COND so the registers come back in the sense data.
        0xE5 => [
            0x85, 0x06, 0x20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xA0, 0xE5, 0,
        ],
        // PIO data-in, one sector, SMART signature in LBA mid/high.
        _ => [
            0x85, 0x08, 0x0E, 0, feature, 0, 1, 0, 1, 0, 0x4F, 0, 0xC2, 0xA0, command, 0,
        ],
    }
}

/// `require_awake`: polling must never spin up a sleeping disk, so an unknown power state is not good enough.
pub fn health(d: &Drive, require_awake: bool) -> Result<Health, Fail> {
    match d.bus {
        "NVMe" => Ok(smart::nvme(&os::nvme_log(d)?)),
        "SATA" | "ATA" | "USB" | "SCSI" => {
            let dev = os::Ata::open(d)?;
            match dev.awake() {
                Some(false) => {
                    return Err(Fail::Other("Drive is in standby and was not woken".into()))
                }
                None if require_awake => return Err(Fail::Other("Power state unknown".into())),
                _ => {}
            }
            let data = dev.read(0xD0)?;
            let thresholds = dev.read(0xD1).ok();
            Ok(smart::ata(&data, thresholds.as_ref(), &d.model))
        }
        "RAID" => Err(Fail::Other("Not reachable behind the RAID driver".into())),
        _ => Err(Fail::Other("No SMART data for this bus".into())),
    }
}

pub fn collect(out: &mut Out) {
    let drives = list();
    let (mut storage, mut health_rows, mut attributes) = (Vec::new(), Vec::new(), Vec::new());
    for d in &drives {
        storage.push(row![
            d.name,
            d.model,
            d.bus,
            d.media,
            size(d.size),
            d.link,
            d.path,
            d.firmware,
            d.serial,
            d.rpm
        ]);
        let h = health(d, false).unwrap_or_else(|e| match e {
            Fail::Other(reason) => {
                // Many USB bridges do not forward SMART.
                if d.bus == "USB" {
                    out.note("SMART over USB", format!("{}: {reason}", d.name), "");
                }
                Health {
                    reason,
                    ..Default::default()
                }
            }
            Fail::Admin => {
                let verdict = [("Good", 0), ("Caution", 1), ("Bad", 2)]
                    .iter()
                    .find(|v| d.os_health == Some(v.1));
                match verdict {
                    Some(v) => Health {
                        verdict: v.0,
                        reason: "Windows summary only, details need administrator".into(),
                        ..Default::default()
                    },
                    None => Health {
                        verdict: NEEDS_ADMIN,
                        ..Default::default()
                    },
                }
            }
        });
        let number = |v: Option<u64>| v.map(|v| v.to_string()).unwrap_or_default();
        health_rows.push(row![
            d.name,
            h.verdict,
            h.reason,
            h.temperature.map(|t| format!("{t} °C")).unwrap_or_default(),
            number(h.power_on_hours),
            number(h.power_cycles),
            h.data_written.map(size).unwrap_or_default(),
            h.life_left.map(|l| format!("{l} %")).unwrap_or_default(),
            d.path,
        ]);
        for a in h.attributes {
            attributes.push(row![
                format!("{}: {} {}", d.name, a.id, a.name),
                number(a.value.map(u64::from)),
                number(a.worst.map(u64::from)),
                number(a.threshold.map(u64::from)),
                a.raw,
            ]);
        }
    }
    let columns = [
        "Drive", "Model", "Bus", "Media", "Size", "Link", "Path", "Firmware", "Serial", "RPM",
    ];
    out.table("hardware/storage", "Drives", &columns, storage);
    let columns = [
        "Drive",
        "Health",
        "Reason",
        "Temperature",
        "Power-on hours",
        "Power cycles",
        "Data written",
        "Life left",
        "Path",
    ];
    out.volatile("hardware/smart", "Drive health", &columns, health_rows);
    let columns = ["Attribute", "Value", "Worst", "Threshold", "Raw"];
    out.volatile(
        "hardware/smart-attributes",
        "SMART attributes",
        &columns,
        attributes,
    );
}

struct Temp {
    drive: Drive,
    value: Option<f64>,
    last_smart: Option<Instant>,
}

/// Drive temperatures: polled every 10 s, SATA over SMART every 60 s and only while spinning.
pub struct Temps {
    drives: Vec<Temp>,
    last: Option<Instant>,
}

impl Temps {
    pub fn new() -> Self {
        Self {
            drives: list()
                .into_iter()
                .map(|drive| Temp {
                    drive,
                    value: None,
                    last_smart: None,
                })
                .collect(),
            last: None,
        }
    }

    pub fn read(&mut self, out: &mut Vec<Reading>) {
        if self
            .last
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            self.last = Some(Instant::now());
            for t in &mut self.drives {
                t.poll();
            }
        }
        for (i, t) in self.drives.iter().enumerate() {
            if let Some(value) = t.value {
                reading(
                    out,
                    format!("disk/temp/{i}"),
                    format!("{} temperature", t.drive.name),
                    ReadingKind::Temperature,
                    value,
                );
            }
        }
    }
}

impl Temp {
    fn poll(&mut self) {
        if let Some(t) = os::temperature(&self.drive) {
            self.value = Some(t);
            return;
        }
        if self.drive.bus != "NVMe" {
            if self
                .last_smart
                .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
            {
                return;
            }
            self.last_smart = Some(Instant::now());
        }
        self.value = health(&self.drive, true)
            .ok()
            .and_then(|h| h.temperature)
            .map(f64::from);
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::{cdb, Drive, Fail};
    use crate::linux::{file_name, list as ls};
    use crate::util::{clean, pcie_link, read};
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    pub fn list() -> Vec<Drive> {
        ls("/sys/block")
            .into_iter()
            .filter_map(|dir| drive(&dir))
            .collect()
    }

    fn drive(dir: &Path) -> Option<Drive> {
        let name = file_name(dir);
        if ["loop", "ram", "zram", "dm-", "md", "sr", "fd", "nbd"]
            .iter()
            .any(|p| name.starts_with(p))
        {
            return None;
        }
        let size = read(dir.join("size")).parse::<u64>().unwrap_or(0) * 512;
        if size == 0 {
            return None;
        }
        let real = std::fs::canonicalize(dir)
            .ok()?
            .to_string_lossy()
            .into_owned();
        let bus = if real.contains("/nvme") {
            "NVMe"
        } else if real.contains("/usb") {
            "USB"
        } else if real.contains("/ata") {
            "SATA"
        } else if real.contains("/virtio") {
            "Virtio"
        } else if name.starts_with("mmc") {
            "MMC"
        } else {
            "SCSI"
        };
        let device = |f: &str| clean(&read(dir.join("device").join(f)));
        let udev = read(format!("/run/udev/data/b{}", read(dir.join("dev"))));
        let udev_serial = udev
            .lines()
            .find_map(|l| l.strip_prefix("E:ID_SERIAL_SHORT="));
        let serial = Some(device("serial"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| clean(udev_serial.unwrap_or("")));
        let firmware = Some(device("firmware_rev"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| device("rev"));
        let media = match read(dir.join("queue/rotational")).as_str() {
            _ if bus == "MMC" => "SSD",
            "1" => "HDD",
            "0" => "SSD",
            _ => "",
        };
        let link = match bus {
            "NVMe" => pcie_link(
                &read(dir.join("device/device/current_link_speed")),
                &read(dir.join("device/device/current_link_width")),
            ),
            "SATA" => sata_link(&real),
            _ => String::new(),
        };
        let path = format!("/dev/{name}");
        Some(Drive {
            model: device("model"),
            bus,
            media,
            size,
            link,
            path,
            firmware,
            serial,
            ..Default::default()
        })
    }

    fn sata_link(real: &str) -> String {
        let port = real
            .split('/')
            .find_map(|p| p.strip_prefix("ata"))
            .unwrap_or("");
        let speed = read(format!("/sys/class/ata_link/link{port}/sata_spd"));
        match speed.strip_suffix(" Gbps") {
            Some(s) => format!("SATA {} Gb/s", s.strip_suffix(".0").unwrap_or(s)),
            None => String::new(),
        }
    }

    /// From the nvme or drivetemp hwmon chip, which needs no root. RHEL 9 kernels have no nvme hwmon.
    pub fn temperature(d: &Drive) -> Option<f64> {
        let device = Path::new("/sys/block")
            .join(file_name(Path::new(&d.path)))
            .join("device");
        let mut chips = ls(&device);
        chips.extend(ls(device.join("hwmon")));
        chips
            .iter()
            .filter(|c| file_name(c).starts_with("hwmon"))
            .find_map(|c| read(c.join("temp1_input")).parse::<f64>().ok())
            .map(|t| t / 1000.0)
    }

    /// `struct nvme_passthru_cmd` from linux/nvme_ioctl.h.
    #[repr(C)]
    #[derive(Default)]
    struct NvmeCommand {
        opcode: u8,
        flags: u8,
        rsvd1: u16,
        nsid: u32,
        cdw2: u32,
        cdw3: u32,
        metadata: u64,
        addr: u64,
        metadata_len: u32,
        data_len: u32,
        cdw10: u32,
        cdw11_15: [u32; 5],
        timeout_ms: u32,
        result: u32,
    }
    const _: () = assert!(size_of::<NvmeCommand>() == 72);

    pub fn nvme_log(d: &Drive) -> Result<[u8; 512], Fail> {
        // "/dev/nvme0n1" -> the controller "/dev/nvme0".
        let controller = d.path.rsplit_once('n').map_or(d.path.as_str(), |p| p.0);
        let file = File::open(controller)?;
        let mut log = [0u8; 512];
        let mut command = NvmeCommand {
            opcode: 0x02, // Get Log Page
            nsid: 0xFFFF_FFFF,
            addr: log.as_mut_ptr() as u64,
            data_len: 512,
            cdw10: 0x007F_0002, // 128 dwords of log 2
            timeout_ms: 5000,
            ..Default::default()
        };
        // SAFETY: NVME_IOCTL_ADMIN_CMD reads the 72 byte command and writes at most data_len bytes into `log`.
        match unsafe { libc::ioctl(file.as_raw_fd(), 0xC048_4E41u32 as _, &mut command) } {
            0 => Ok(log),
            s if s > 0 => Err(Fail::Other(format!("NVMe status 0x{s:X}"))),
            _ => Err(std::io::Error::last_os_error().into()),
        }
    }

    /// `sg_io_hdr_t` from scsi/sg.h.
    #[repr(C)]
    struct SgIo {
        interface_id: i32,
        dxfer_direction: i32,
        cmd_len: u8,
        mx_sb_len: u8,
        iovec_count: u16,
        dxfer_len: u32,
        dxferp: *mut c_void,
        cmdp: *const u8,
        sbp: *mut u8,
        timeout: u32,
        flags: u32,
        pack_id: i32,
        usr_ptr: *mut c_void,
        status: u8,
        masked_status: u8,
        msg_status: u8,
        sb_len_wr: u8,
        host_status: u16,
        driver_status: u16,
        resid: i32,
        duration: u32,
        info: u32,
    }

    pub struct Ata(File);

    impl Ata {
        pub fn open(d: &Drive) -> Result<Self, Fail> {
            Ok(Self(
                OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&d.path)?,
            ))
        }

        fn send(&self, cdb: [u8; 16], data: &mut [u8], sense: &mut [u8; 32]) -> Result<u8, Fail> {
            let mut io = SgIo {
                interface_id: 'S' as i32,
                dxfer_direction: if data.is_empty() { -1 } else { -3 },
                cmd_len: 16,
                mx_sb_len: 32,
                iovec_count: 0,
                dxfer_len: data.len() as u32,
                dxferp: data.as_mut_ptr().cast(),
                cmdp: cdb.as_ptr(),
                sbp: sense.as_mut_ptr(),
                timeout: 5000,
                flags: 0,
                pack_id: 0,
                usr_ptr: std::ptr::null_mut(),
                status: 0,
                masked_status: 0,
                msg_status: 0,
                sb_len_wr: 0,
                host_status: 0,
                driver_status: 0,
                resid: 0,
                duration: 0,
                info: 0,
            };
            // SAFETY: SG_IO only touches the header and the three buffers above, within the lengths given.
            if unsafe { libc::ioctl(self.0.as_raw_fd(), 0x2285, &mut io) } < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            match io.host_status == 0 && io.resid == 0 {
                true => Ok(io.status),
                false => Err(Fail::Other(
                    "Drive or bridge rejected the SMART command".into(),
                )),
            }
        }

        pub fn awake(&self) -> Option<bool> {
            let mut sense = [0u8; 32];
            self.send(cdb(0xE5, 0), &mut [], &mut sense).ok()?;
            crate::smart::power_count(&sense).map(|count| count != 0)
        }

        /// One SMART page: feature D0 = data, D1 = thresholds.
        pub fn read(&self, feature: u8) -> Result<[u8; 512], Fail> {
            let mut data = [0u8; 512];
            match self.send(cdb(0xB0, feature), &mut data, &mut [0; 32])? {
                0 => Ok(data),
                _ => Err(Fail::Other(
                    "Drive or bridge rejected the SMART command".into(),
                )),
            }
        }
    }
}

#[cfg(windows)]
mod os {
    use super::{cdb, Drive, Fail};
    use crate::util::clean;
    use crate::windows::{device_link, number, query, text, Handle};
    use std::mem::offset_of;
    use windows::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, GENERIC_READ,
        GENERIC_WRITE,
    };
    use windows::Win32::Storage::IscsiDisc::*;
    use windows::Win32::System::Ioctl::*;

    fn open(path: &str, access: u32) -> Result<Handle, Fail> {
        Handle::open(path, access).map_err(fail)
    }

    fn fail(e: windows::core::Error) -> Fail {
        let unsupported = [ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED]
            .iter()
            .any(|code| e.code() == code.to_hresult());
        match () {
            () if e.code() == ERROR_ACCESS_DENIED.to_hresult() => Fail::Admin,
            // Virtual disks and many bridges: "Incorrect function." tells the user nothing.
            () if unsupported => Fail::Other("This drive does not report health data".into()),
            () => Fail::Other(e.message()),
        }
    }

    pub fn list() -> Vec<Drive> {
        let mut disks = query("root\\cimv2", "SELECT Index, Model, Size, FirmwareRevision, SerialNumber, PNPDeviceID FROM Win32_DiskDrive")
            .unwrap_or_default();
        disks.sort_by_key(|d| number(d, "Index"));
        let physical = query(
            "root\\Microsoft\\Windows\\Storage",
            "SELECT DeviceId, BusType, MediaType, SpindleSpeed, HealthStatus FROM MSFT_PhysicalDisk",
        )
        .unwrap_or_default();
        disks
            .iter()
            .filter_map(|d| {
                let index = number(d, "Index")?;
                let path = format!("\\\\.\\PhysicalDrive{index}");
                let p = physical
                    .iter()
                    .find(|p| number(p, "DeviceId") == Some(index));
                let get = |key: &str| p.and_then(|p| number(p, key));
                let (bus_code, rotates) = match get("BusType") {
                    Some(bus) => (bus, None),
                    None => descriptor(&path),
                };
                let bus = match bus_code {
                    1 => "SCSI",
                    3 => "ATA",
                    7 => "USB",
                    8 => "RAID",
                    10 => "SCSI",
                    11 => "SATA",
                    12 => "SD",
                    13 => "MMC",
                    17 => "NVMe",
                    14 | 15 => "Virtual",
                    _ => "",
                };
                let media = match (get("MediaType"), rotates) {
                    (Some(3), _) | (_, Some(true)) => "HDD",
                    (Some(4), _) | (_, Some(false)) => "SSD",
                    _ if bus == "NVMe" => "SSD",
                    _ => "",
                };
                let id = text(d, "PNPDeviceID");
                Some(Drive {
                    model: clean(&text(d, "Model")),
                    bus,
                    media,
                    size: number(d, "Size").unwrap_or(0),
                    // For other buses this would be the controller's link.
                    link: if bus == "NVMe" {
                        device_link(&id, false)
                    } else {
                        String::new()
                    },
                    path,
                    firmware: clean(&text(d, "FirmwareRevision")),
                    serial: clean(&text(d, "SerialNumber")),
                    rpm: get("SpindleSpeed")
                        .filter(|r| *r > 0 && *r < u64::from(u32::MAX))
                        .map(|r| r.to_string())
                        .unwrap_or_default(),
                    os_health: get("HealthStatus"),
                    name: String::new(),
                })
            })
            .collect()
    }

    /// STORAGE_PROPERTY_QUERY with a zero-access handle; returns the reply bytes.
    fn property(path: &str, id: STORAGE_PROPERTY_ID) -> Option<[u8; 64]> {
        let mut query = [0u8; 12];
        query[..4].copy_from_slice(&id.0.to_le_bytes());
        let mut reply = [0u8; 64];
        open(path, 0)
            .ok()?
            .ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &query, &mut reply)
            .ok()?;
        Some(reply)
    }

    /// (STORAGE_BUS_TYPE, spins) for systems where MSFT_PhysicalDisk is not readable.
    fn descriptor(path: &str) -> (u64, Option<bool>) {
        let bus = property(path, StorageDeviceProperty).map_or(0, |r| u64::from(r[28]));
        let seek = property(path, StorageDeviceSeekPenaltyProperty).map(|r| r[8] != 0);
        (bus, seek)
    }

    pub fn temperature(d: &Drive) -> Option<f64> {
        let reply = property(&d.path, StorageDeviceTemperatureProperty)?;
        // STORAGE_TEMPERATURE_DATA_DESCRIPTOR: InfoCount at 12, TemperatureInfo[0].Temperature at 26.
        let count = u16::from_le_bytes([reply[12], reply[13]]);
        let celsius = i16::from_le_bytes([reply[26], reply[27]]);
        (count > 0 && (1..150).contains(&celsius)).then(|| f64::from(celsius))
    }

    pub fn nvme_log(d: &Drive) -> Result<[u8; 512], Fail> {
        // STORAGE_PROPERTY_QUERY (8 bytes) + STORAGE_PROTOCOL_SPECIFIC_DATA (40) + 512 bytes of log.
        let mut request = [0u8; 8 + 40 + 512];
        let fields = [
            (0, StorageDeviceProtocolSpecificProperty.0 as u32),
            (4, PropertyStandardQuery.0 as u32),
            (8, ProtocolTypeNvme.0 as u32),
            (12, NVMeDataTypeLogPage.0 as u32),
            (16, 2),   // log page 02h
            (24, 40),  // data offset
            (28, 512), // data length
        ];
        for (at, value) in fields {
            request[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut last = Fail::Other("NVMe query failed".into());
        // The IOCTL is FILE_ANY_ACCESS, so try without any rights first.
        for access in [0, GENERIC_READ.0, GENERIC_READ.0 | GENERIC_WRITE.0] {
            let mut reply = [0u8; 8 + 40 + 512];
            match open(&d.path, access).and_then(|h| {
                h.ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &request, &mut reply)
                    .map_err(fail)
            }) {
                Ok(returned) => {
                    // ProtocolDataOffset counts from the start of the specific data, byte 8.
                    let start = 8
                        + u32::from_le_bytes([reply[24], reply[25], reply[26], reply[27]]) as usize;
                    let data = reply
                        .get(start..start.saturating_add(512))
                        .filter(|_| start + 512 <= returned);
                    return data
                        .and_then(|d| d.try_into().ok())
                        .ok_or(Fail::Other("short NVMe reply".into()));
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    #[repr(C)]
    #[derive(Default)]
    struct AtaBuffer {
        header: ATA_PASS_THROUGH_EX,
        data: Sector,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ScsiBuffer {
        header: SCSI_PASS_THROUGH,
        sense: [u8; 32],
        data: Sector,
    }

    #[repr(C)]
    struct Sector([u8; 512]);

    impl Default for Sector {
        fn default() -> Self {
            Self([0; 512])
        }
    }

    /// SATA goes through ATA pass-through, USB bridges through SCSI (SAT). Both need a read+write handle.
    pub struct Ata {
        handle: Handle,
        scsi: bool,
    }

    impl Ata {
        pub fn open(d: &Drive) -> Result<Self, Fail> {
            Ok(Self {
                handle: open(&d.path, GENERIC_READ.0 | GENERIC_WRITE.0)?,
                scsi: d.bus == "USB",
            })
        }

        /// Returns the sector count register and the data sector.
        fn send(&self, command: u8, feature: u8) -> Result<(Option<u8>, [u8; 512]), Fail> {
            let rejected = || Fail::Other("Drive or bridge rejected the SMART command".into());
            let has_data = command != 0xE5;
            if self.scsi {
                let mut b = ScsiBuffer::default();
                b.header.Length = size_of::<SCSI_PASS_THROUGH>() as u16;
                b.header.CdbLength = 16;
                b.header.SenseInfoLength = 32;
                b.header.DataIn = if has_data {
                    SCSI_IOCTL_DATA_IN as u8
                } else {
                    SCSI_IOCTL_DATA_UNSPECIFIED as u8
                };
                b.header.DataTransferLength = if has_data { 512 } else { 0 };
                b.header.TimeOutValue = 5;
                b.header.DataBufferOffset = offset_of!(ScsiBuffer, data);
                b.header.SenseInfoOffset = offset_of!(ScsiBuffer, sense) as u32;
                b.header.Cdb = cdb(command, feature);
                self.handle
                    .ioctl_in_place(IOCTL_SCSI_PASS_THROUGH, &mut b)
                    .map_err(fail)?;
                if has_data && b.header.ScsiStatus != 0 {
                    return Err(rejected());
                }
                Ok((crate::smart::power_count(&b.sense), b.data.0))
            } else {
                let mut b = AtaBuffer::default();
                b.header.Length = size_of::<ATA_PASS_THROUGH_EX>() as u16;
                b.header.AtaFlags =
                    (ATA_FLAGS_DRDY_REQUIRED | if has_data { ATA_FLAGS_DATA_IN } else { 0 }) as u16;
                b.header.DataTransferLength = if has_data { 512 } else { 0 };
                b.header.TimeOutValue = 5;
                b.header.DataBufferOffset = offset_of!(AtaBuffer, data);
                b.header.CurrentTaskFile = match has_data {
                    true => [feature, 1, 1, 0x4F, 0xC2, 0xA0, command, 0],
                    false => [0, 0, 0, 0, 0, 0xA0, command, 0],
                };
                self.handle
                    .ioctl_in_place(IOCTL_ATA_PASS_THROUGH, &mut b)
                    .map_err(fail)?;
                // Returned task file: [1] sector count, [6] status with bit 0 = error.
                if b.header.CurrentTaskFile[6] & 1 != 0 {
                    return Err(rejected());
                }
                Ok((Some(b.header.CurrentTaskFile[1]), b.data.0))
            }
        }

        pub fn awake(&self) -> Option<bool> {
            self.send(0xE5, 0).ok()?.0.map(|count| count != 0)
        }

        pub fn read(&self, feature: u8) -> Result<[u8; 512], Fail> {
            Ok(self.send(0xB0, feature)?.1)
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    use super::{Drive, Fail};

    pub fn list() -> Vec<Drive> {
        Vec::new()
    }
    pub fn temperature(_: &Drive) -> Option<f64> {
        None
    }
    pub fn nvme_log(_: &Drive) -> Result<[u8; 512], Fail> {
        Err(Fail::Other("not supported".into()))
    }
    pub struct Ata;
    impl Ata {
        pub fn open(_: &Drive) -> Result<Self, Fail> {
            Err(Fail::Other("not supported".into()))
        }
        pub fn awake(&self) -> Option<bool> {
            None
        }
        pub fn read(&self, _: u8) -> Result<[u8; 512], Fail> {
            Err(Fail::Other("not supported".into()))
        }
    }
}
