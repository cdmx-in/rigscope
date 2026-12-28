//! Windows: WMI tables, registry, PDH counters and device properties.
use crate::sensors::reading;
use crate::util::{
    cim_date, date_time, env_value, pcie_gen, program_only, row, Collector, Out, NEEDS_ADMIN,
};
use crate::{edid, pawnio};
use rig_core::{Reading, ReadingKind};
use std::collections::HashMap;
use windows::core::{GUID, HSTRING, PWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::DEVPROPTYPE;
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, DEVPROPKEY, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE, HLOCAL,
};
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::{
    PowerEnumerate, PowerGetActiveScheme, PowerReadFriendlyName, ACCESS_SCHEME,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::UI::Shell::IsUserAnAdmin;
use wmi::{AuthLevel, Variant, WMIConnection};

pub const COLLECTORS: &[Collector] = &[
    ("Devices and system (WMI)", cimv2),
    ("Monitors", displays),
    ("Routes and connections", network),
    ("Scheduled tasks", tasks),
    ("Installed programs", programs),
    ("Security", security),
    ("Access", access),
];

/// Sets up COM and its process-wide security once, before several threads race to do it.
pub fn init_com() {
    let _ = WMIConnection::new();
}

pub fn is_admin() -> bool {
    // SAFETY: no arguments.
    unsafe { IsUserAnAdmin() }.as_bool()
}

/// A file, device or mutex handle, closed on drop.
pub struct Handle(HANDLE);

// SAFETY: kernel handles belong to the process, not to a thread.
unsafe impl Send for Handle {}

impl Handle {
    pub fn open(path: &str, access: u32) -> windows::core::Result<Self> {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        // SAFETY: the path outlives the call and no template or security attributes are passed.
        let handle = unsafe {
            CreateFileW(
                &HSTRING::from(path),
                access,
                share,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }?;
        Ok(Self(handle))
    }

    pub fn from_raw(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }

    /// Returns the number of bytes written to `output`.
    pub fn ioctl(
        &self,
        code: u32,
        input: &[u8],
        output: &mut [u8],
    ) -> windows::core::Result<usize> {
        let mut returned = 0u32;
        // SAFETY: both lengths are the lengths of the slices.
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                Some(input.as_ptr().cast()),
                input.len() as u32,
                Some(output.as_mut_ptr().cast()),
                output.len() as u32,
                Some(&mut returned),
                None,
            )
        }?;
        Ok((returned as usize).min(output.len()))
    }

    /// For IOCTLs that take one plain `repr(C)` buffer as input and output.
    pub fn ioctl_in_place<T>(&self, code: u32, buffer: &mut T) -> windows::core::Result<()> {
        let pointer = std::ptr::from_mut(buffer);
        let length = size_of::<T>() as u32;
        let mut returned = 0u32;
        // SAFETY: the driver reads and writes at most `length` bytes of the buffer.
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                Some(pointer.cast()),
                length,
                Some(pointer.cast()),
                length,
                Some(&mut returned),
                None,
            )
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub struct Key(HKEY);

impl Key {
    pub fn open(root: HKEY, path: &str, view: REG_SAM_FLAGS) -> Option<Self> {
        let mut key = HKEY::default();
        // SAFETY: `key` receives the new handle only on success.
        let status =
            unsafe { RegOpenKeyExW(root, &HSTRING::from(path), None, KEY_READ | view, &mut key) };
        (status == ERROR_SUCCESS).then_some(Self(key))
    }

    fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        // Key names are at most 255 characters.
        let mut name = [0u16; 256];
        loop {
            let mut length = name.len() as u32;
            // SAFETY: `length` is the capacity of `name` in characters.
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    names.len() as u32,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status != ERROR_SUCCESS {
                return names;
            }
            names.push(String::from_utf16_lossy(
                &name[..(length as usize).min(name.len())],
            ));
        }
    }

    pub fn bytes(&self, value: &str) -> Option<Vec<u8>> {
        let value = HSTRING::from(value);
        let mut length = 0u32;
        // SAFETY: a null data pointer asks for the size only.
        if unsafe { RegQueryValueExW(self.0, &value, None, None, None, Some(&mut length)) }
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut data = vec![0u8; length as usize];
        // SAFETY: `length` is the capacity of `data`.
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                &value,
                None,
                None,
                Some(data.as_mut_ptr()),
                Some(&mut length),
            )
        };
        data.truncate(length as usize);
        (status == ERROR_SUCCESS).then_some(data)
    }

    pub fn string(&self, value: &str) -> String {
        let utf16: Vec<u16> = self
            .bytes(value)
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&utf16)
            .trim_matches(['\0', ' '])
            .to_string()
    }

    fn dword(&self, value: &str) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(value)?.try_into().ok()?))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: we own the key.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// `PCIe 4.0 x4` from the device or the nearest of its parents that has a link.
pub fn device_link(instance_id: &str, maximum: bool) -> String {
    let (speed, width) = match maximum {
        true => (
            DEVPKEY_PciDevice_MaxLinkSpeed,
            DEVPKEY_PciDevice_MaxLinkWidth,
        ),
        false => (
            DEVPKEY_PciDevice_CurrentLinkSpeed,
            DEVPKEY_PciDevice_CurrentLinkWidth,
        ),
    };
    let property = |node: u32, key: &DEVPROPKEY| {
        let (mut kind, mut value, mut length) = (DEVPROPTYPE::default(), 0u32, 4u32);
        // SAFETY: `length` is the size of `value`.
        let status = unsafe {
            CM_Get_DevNode_PropertyW(
                node,
                key,
                &mut kind,
                Some(std::ptr::from_mut(&mut value).cast()),
                &mut length,
                0,
            )
        };
        (status == CR_SUCCESS && length == 4).then_some(value)
    };
    let mut node = 0u32;
    // SAFETY: the id outlives the call.
    if unsafe {
        CM_Locate_DevNodeW(
            &mut node,
            &HSTRING::from(instance_id),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    } != CR_SUCCESS
    {
        return String::new();
    }
    for _ in 0..5 {
        if let (Some(s), Some(w)) = (property(node, &speed), property(node, &width)) {
            return pcie_gen(s, w);
        }
        let mut parent = 0;
        // SAFETY: `node` is a devnode returned by the configuration manager.
        if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
            break;
        }
        node = parent;
    }
    String::new()
}

pub type Row = HashMap<String, Variant>;

/// At most `limit` objects of a WQL query.
fn fetch(connection: &WMIConnection, wql: &str, limit: usize) -> Result<Vec<Row>, String> {
    let objects = connection.exec_query(wql).map_err(|e| e.to_string())?;
    objects
        .take(limit)
        .map(|o| o.and_then(|o| o.into_desr()).map_err(|e| e.to_string()))
        .collect()
}

/// A one-off query. `WMIConnection` is not `Send`, so each thread opens its own.
pub fn query(namespace: &str, wql: &str) -> Result<Vec<Row>, String> {
    let connection = WMIConnection::with_namespace_path(namespace).map_err(|e| e.to_string())?;
    fetch(&connection, wql, usize::MAX)
}

fn render(value: &Variant) -> String {
    match value {
        Variant::String(s) => s.trim().to_string(),
        Variant::Bool(b) => if *b { "Yes" } else { "No" }.to_string(),
        Variant::I1(n) => n.to_string(),
        Variant::I2(n) => n.to_string(),
        Variant::I4(n) => n.to_string(),
        Variant::I8(n) => n.to_string(),
        Variant::UI1(n) => n.to_string(),
        Variant::UI2(n) => n.to_string(),
        Variant::UI4(n) => n.to_string(),
        Variant::UI8(n) => n.to_string(),
        Variant::R4(n) => n.to_string(),
        Variant::R8(n) => n.to_string(),
        Variant::Array(items) => items.iter().map(render).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

pub fn text(row: &Row, key: &str) -> String {
    row.get(key).map(render).unwrap_or_default()
}

pub fn number(row: &Row, key: &str) -> Option<u64> {
    text(row, key).parse().ok()
}

#[derive(Clone, Copy)]
enum Fmt {
    Text,
    Date,
    /// A command line without its arguments.
    Program,
    Map(&'static [(u64, &'static str)]),
}
use Fmt::{Date, Map, Program, Text};

struct Table<'a> {
    id: &'a str,
    title: &'a str,
    volatile: bool,
    from: &'a str,
    /// (header, WMI property, format). An empty property gives an empty column.
    cols: &'a [(&'a str, &'a str, Fmt)],
}

fn table(connection: &WMIConnection, out: &mut Out, t: &Table, limit: usize) {
    let mut properties: Vec<&str> = t
        .cols
        .iter()
        .map(|c| c.1)
        .filter(|p| !p.is_empty())
        .collect();
    properties.dedup();
    let wql = format!("SELECT {} FROM {}", properties.join(","), t.from);
    let found = fetch(connection, &wql, limit).unwrap_or_else(|e| {
        out.note(t.title, e, "");
        Vec::new()
    });
    let mut rows: Vec<Vec<String>> = found
        .iter()
        .map(|r| {
            let mut row: Vec<String> = t
                .cols
                .iter()
                .map(|&(_, property, format)| match format {
                    Text => text(r, property),
                    Date => cim_date(&text(r, property)),
                    Program => program_only(&text(r, property)),
                    Map(names) => {
                        let v = number(r, property);
                        names
                            .iter()
                            .find(|n| Some(n.0) == v)
                            .map_or_else(|| text(r, property), |n| n.1.to_string())
                    }
                })
                .collect();
            // A device without a driver may have no name; it must not vanish from the list.
            if row[0].is_empty() && t.cols.last().is_some_and(|c| c.0 == "ID") {
                row[0] = row[row.len() - 1].clone();
            }
            row
        })
        .collect();
    rows.sort();
    let headers: Vec<&str> = t.cols.iter().map(|c| c.0).collect();
    out.table(t.id, t.title, &headers, rows).volatile |= t.volatile;
}

fn tables(out: &mut Out, namespace: &str, list: &[Table]) {
    match WMIConnection::with_namespace_path(namespace) {
        Ok(connection) => list
            .iter()
            .for_each(|t| table(&connection, out, t, usize::MAX)),
        Err(e) => list.iter().for_each(|t| out.note(t.title, &e, "")),
    }
}

const PNP: &[(&str, &str, Fmt)] = &[
    ("Device", "Name", Text),
    ("Manufacturer", "Manufacturer", Text),
    ("Class", "PNPClass", Text),
    ("Status", "Status", Text),
    ("ID", "PNPDeviceID", Text),
];

const LOGON_TYPES: &[(u64, &str)] = &[
    (0, "System"),
    (2, "Interactive"),
    (3, "Network"),
    (4, "Batch"),
    (5, "Service"),
    (7, "Unlock"),
    (10, "Remote"),
    (11, "Cached"),
];
const LICENSE_STATUS: &[(u64, &str)] = &[
    (0, "Unlicensed"),
    (1, "Licensed"),
    (2, "Initial grace"),
    (3, "Tolerance grace"),
    (4, "Non-genuine grace"),
    (5, "Notification"),
    (6, "Extended grace"),
];

fn cimv2(out: &mut Out) {
    let t = |id, title, from, cols| Table {
        id,
        title,
        volatile: false,
        from,
        cols,
    };
    let v = |id, title, from, cols| Table {
        id,
        title,
        volatile: true,
        from,
        cols,
    };
    let day_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        - 86400;
    let stamp: String = date_time(day_ago)
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    // The time bound is mandatory: the class is very slow without it.
    let events = format!("Win32_NTLogEvent WHERE Logfile='System' AND EventType<=2 AND TimeGenerated>='{stamp}00.000000+000'");
    let list = [
        t(
            "hardware/pci",
            "PCI devices",
            "Win32_PnPEntity WHERE PNPDeviceID LIKE 'PCI\\\\%'",
            PNP,
        ),
        t(
            "hardware/usb",
            "USB devices",
            "Win32_PnPEntity WHERE PNPDeviceID LIKE 'USB\\\\%'",
            PNP,
        ),
        t(
            "hardware/problems",
            "Problem devices",
            "Win32_PnPEntity WHERE ConfigManagerErrorCode<>0",
            &[
                ("Device", "Name", Text),
                ("Error code", "ConfigManagerErrorCode", Text),
                ("Status", "Status", Text),
                ("ID", "PNPDeviceID", Text),
            ],
        ),
        t(
            "hardware/audio",
            "Audio devices",
            "Win32_SoundDevice",
            &[
                ("Device", "Name", Text),
                ("Manufacturer", "Manufacturer", Text),
                ("Status", "Status", Text),
            ],
        ),
        t(
            "hardware/input",
            "Input devices",
            "Win32_Keyboard",
            &[
                ("Device", "Name", Text),
                ("Description", "Description", Text),
            ],
        ),
        t(
            "hardware/input",
            "Input devices",
            "Win32_PointingDevice",
            &[
                ("Device", "Name", Text),
                ("Description", "Description", Text),
            ],
        ),
        t(
            "hardware/printers",
            "Printers",
            "Win32_Printer",
            &[
                ("Printer", "Name", Text),
                ("Driver", "DriverName", Text),
                ("Port", "PortName", Text),
                ("Shared", "Shared", Text),
                ("Default", "Default", Text),
            ],
        ),
        t(
            "system/drivers",
            "Drivers",
            "Win32_PnPSignedDriver",
            &[
                ("Driver", "DeviceName", Text),
                ("Version", "DriverVersion", Text),
                ("Date", "DriverDate", Date),
                ("Manufacturer", "Manufacturer", Text),
                ("Signed", "IsSigned", Text),
                ("Start mode", "", Text),
                ("Path", "", Text),
            ],
        ),
        t(
            "system/drivers",
            "Drivers",
            "Win32_SystemDriver",
            &[
                ("Driver", "DisplayName", Text),
                ("Version", "", Text),
                ("Date", "", Text),
                ("Manufacturer", "", Text),
                ("Signed", "", Text),
                ("Start mode", "StartMode", Text),
                ("Path", "PathName", Program),
            ],
        ),
        t(
            "system/users",
            "Local users",
            "Win32_UserAccount WHERE LocalAccount=TRUE",
            &[
                ("User", "Name", Text),
                ("Full name", "FullName", Text),
                ("Disabled", "Disabled", Text),
                ("SID", "SID", Text),
            ],
        ),
        t(
            "system/groups",
            "Local groups",
            "Win32_Group WHERE LocalAccount=TRUE",
            &[
                ("Group", "Name", Text),
                ("Description", "Description", Text),
                ("SID", "SID", Text),
            ],
        ),
        v(
            "system/sessions",
            "Sessions",
            "Win32_LogonSession",
            &[
                ("Logon ID", "LogonId", Text),
                ("Type", "LogonType", Map(LOGON_TYPES)),
                ("Started", "StartTime", Date),
            ],
        ),
        t(
            "system/shares",
            "Shared folders",
            "Win32_Share",
            &[
                ("Share", "Name", Text),
                ("Path", "Path", Text),
                ("Description", "Description", Text),
            ],
        ),
        t(
            "software/updates",
            "Windows updates",
            "Win32_QuickFixEngineering",
            &[
                ("Update", "HotFixID", Text),
                ("Description", "Description", Text),
                ("Installed", "InstalledOn", Text),
                ("By", "InstalledBy", Text),
            ],
        ),
        t(
            "software/startup",
            "Startup programs",
            "Win32_StartupCommand",
            &[
                ("Name", "Name", Text),
                ("Location", "Location", Text),
                ("User", "User", Text),
                ("Command", "Command", Program),
            ],
        ),
        t(
            "software/licenses",
            "Licences",
            "SoftwareLicensingProduct WHERE PartialProductKey IS NOT NULL",
            &[
                ("Product", "Name", Text),
                ("Partial key", "PartialProductKey", Text),
                ("Status", "LicenseStatus", Map(LICENSE_STATUS)),
            ],
        ),
    ];
    let connection = match WMIConnection::with_namespace_path("root\\cimv2") {
        Ok(c) => c,
        Err(e) => return out.note("Windows devices and system (WMI)", e, ""),
    };
    for spec in &list {
        table(&connection, out, spec, usize::MAX);
    }
    let cols = [
        ("Time", "TimeGenerated", Date),
        ("Source", "SourceName", Text),
        ("Event", "EventCode", Text),
        ("Message", "Message", Text),
    ];
    table(
        &connection,
        out,
        &v(
            "system/events",
            "Recent errors and warnings",
            &events,
            &cols,
        ),
        200,
    );
    if let Some(s) = out.sections.iter_mut().find(|s| s.id == "system/events") {
        for row in &mut s.rows {
            let message: String = row[3]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(300)
                .collect();
            row[3] = env_value("", &message);
        }
    }

    // One (slow) query feeds both the fixed and the changing half.
    let services = fetch(
        &connection,
        "SELECT Name,DisplayName,StartMode,StartName,PathName,State FROM Win32_Service",
        usize::MAX,
    )
    .unwrap_or_else(|e| {
        out.note("Services", e, "");
        Vec::new()
    });
    let mut fixed: Vec<Vec<String>> = services
        .iter()
        .map(|r| {
            let mut row =
                ["Name", "DisplayName", "StartMode", "StartName", "PathName"].map(|p| text(r, p));
            row[4] = program_only(&row[4]);
            row.to_vec()
        })
        .collect();
    let mut state: Vec<Vec<String>> = services
        .iter()
        .map(|r| row![text(r, "Name"), text(r, "State")])
        .collect();
    fixed.sort();
    state.sort();
    out.table(
        "system/services",
        "Services",
        &["Service", "Display name", "Start mode", "Account", "Path"],
        fixed,
    );
    out.volatile(
        "system/service-state",
        "Service state",
        &["Service", "State"],
        state,
    );

    let system = |wql: &str| {
        fetch(&connection, wql, 1)
            .ok()
            .and_then(|r| r.into_iter().next())
            .unwrap_or_default()
    };
    let os = system("SELECT Caption,BuildNumber,InstallDate FROM Win32_OperatingSystem");
    let pc = system("SELECT Domain,Manufacturer,Model FROM Win32_ComputerSystem");
    out.fields(
        "system/os",
        "Operating system",
        [
            ("Edition", text(&os, "Caption")),
            ("Build", text(&os, "BuildNumber")),
            ("Installed", cim_date(&text(&os, "InstallDate"))),
            ("Domain or workgroup", text(&pc, "Domain")),
            ("Computer manufacturer", text(&pc, "Manufacturer")),
            ("Computer model", text(&pc, "Model")),
        ],
    );

    power_plans(out);
}

/// The power API, as `powercfg /list` uses: WMI's `Win32_PowerPlan` refuses standard users.
fn power_plans(out: &mut Out) {
    let mut pointer = std::ptr::null_mut();
    // SAFETY: on success `pointer` is a GUID that the caller frees with LocalFree.
    let active = unsafe {
        (PowerGetActiveScheme(None, &mut pointer) == ERROR_SUCCESS).then(|| {
            let guid = *pointer;
            LocalFree(Some(HLOCAL(pointer.cast())));
            guid
        })
    };
    let mut rows = Vec::new();
    for index in 0.. {
        let mut scheme = GUID::zeroed();
        let mut size = size_of::<GUID>() as u32;
        // SAFETY: `size` is the size of `scheme`.
        let status = unsafe {
            PowerEnumerate(
                None,
                None,
                None,
                ACCESS_SCHEME,
                index,
                Some(std::ptr::from_mut(&mut scheme).cast()),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            if status != ERROR_NO_MORE_ITEMS {
                out.note("Power plans", format!("error {}", status.0), "");
            }
            break;
        }
        let mut name = [0u16; 256];
        let mut size = size_of_val(&name) as u32;
        // SAFETY: `size` is the size of `name` in bytes.
        let status = unsafe {
            PowerReadFriendlyName(
                None,
                Some(&scheme),
                None,
                None,
                Some(name.as_mut_ptr().cast()),
                &mut size,
            )
        };
        let name = match status {
            ERROR_SUCCESS => String::from_utf16_lossy(&name)
                .trim_end_matches('\0')
                .to_string(),
            _ => format!("{scheme:?}"),
        };
        let is_active = if active == Some(scheme) { "Yes" } else { "No" };
        rows.push(row![name, is_active]);
    }
    rows.sort();
    out.table("system/power", "Power plans", &["Plan", "Active"], rows);
}

fn network(out: &mut Out) {
    const STATES: &[(u64, &str)] = &[
        (1, "Closed"),
        (2, "Listen"),
        (3, "SynSent"),
        (4, "SynReceived"),
        (5, "Established"),
        (6, "FinWait1"),
        (7, "FinWait2"),
        (8, "CloseWait"),
        (9, "Closing"),
        (10, "LastAck"),
        (11, "TimeWait"),
        (12, "DeleteTcb"),
        (100, "Bound"),
    ];
    tables(
        out,
        "root\\StandardCimv2",
        &[
            Table {
                id: "system/routes",
                title: "Routes",
                volatile: true,
                from: "MSFT_NetRoute",
                cols: &[
                    ("Destination", "DestinationPrefix", Text),
                    ("Gateway", "NextHop", Text),
                    ("Interface", "InterfaceAlias", Text),
                    ("Metric", "RouteMetric", Text),
                ],
            },
            Table {
                id: "system/connections",
                title: "Connections",
                volatile: true,
                from: "MSFT_NetTCPConnection",
                cols: &[
                    ("Local address", "LocalAddress", Text),
                    ("Local port", "LocalPort", Text),
                    ("Remote address", "RemoteAddress", Text),
                    ("Remote port", "RemotePort", Text),
                    ("State", "State", Map(STATES)),
                    ("PID", "OwningProcess", Text),
                ],
            },
        ],
    );
}

/// MAC (upper case) to [driver, description, DHCP, DNS servers].
pub fn adapter_info() -> HashMap<String, [String; 4]> {
    let wql = "SELECT MACAddress,ServiceName,Description,DHCPEnabled,DNSServerSearchOrder FROM Win32_NetworkAdapterConfiguration WHERE IPEnabled=TRUE";
    query("root\\cimv2", wql)
        .unwrap_or_default()
        .iter()
        .map(|r| {
            let info = [
                "ServiceName",
                "Description",
                "DHCPEnabled",
                "DNSServerSearchOrder",
            ]
            .map(|p| text(r, p));
            (text(r, "MACAddress").to_uppercase(), info)
        })
        .collect()
}

fn displays(out: &mut Out) {
    let monitors = query(
        "root\\wmi",
        "SELECT InstanceName FROM WmiMonitorID WHERE Active=TRUE",
    )
    .unwrap_or_else(|e| {
        out.note("Monitors", e, "");
        Vec::new()
    });
    let mut rows: Vec<Vec<String>> = monitors
        .iter()
        .filter_map(|m| {
            let instance = text(m, "InstanceName");
            let instance = instance.strip_suffix("_0").unwrap_or(&instance);
            let path = format!("SYSTEM\\CurrentControlSet\\Enum\\{instance}\\Device Parameters");
            let edid = Key::open(HKEY_LOCAL_MACHINE, &path, KEY_WOW64_64KEY)?.bytes("EDID")?;
            Some(edid::parse(&edid)?.row(instance))
        })
        .collect();
    rows.sort();
    out.table("hardware/displays", "Displays", edid::COLUMNS, rows);
}

fn tasks(out: &mut Out) {
    let tasks = query(
        "root\\Microsoft\\Windows\\TaskScheduler",
        "SELECT TaskName,TaskPath,Author,State FROM MSFT_ScheduledTask",
    )
    .unwrap_or_else(|e| {
        out.note("Scheduled tasks", e, "");
        Vec::new()
    });
    let mut rows: Vec<Vec<String>> = tasks
        .iter()
        .map(|t| {
            // Ready/Running changes by itself; only disabled (1) is configuration.
            let enabled = if number(t, "State") == Some(1) {
                "No"
            } else {
                "Yes"
            };
            row![
                format!("{}{}", text(t, "TaskPath"), text(t, "TaskName")),
                text(t, "Author"),
                enabled
            ]
        })
        .collect();
    rows.sort();
    out.table(
        "software/tasks",
        "Scheduled tasks",
        &["Task", "Author", "Enabled"],
        rows,
    );
}

/// From the uninstall keys. Never `Win32_Product`: querying it starts an MSI repair check.
fn programs(out: &mut Out) {
    const PATH: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    let mut rows = Vec::new();
    for (hive, view) in [
        (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        (HKEY_CURRENT_USER, KEY_WOW64_64KEY),
    ] {
        let Some(root) = Key::open(hive, PATH, view) else {
            continue;
        };
        for name in root.subkeys() {
            let Some(key) = Key::open(hive, &format!("{PATH}\\{name}"), view) else {
                continue;
            };
            if key.dword("SystemComponent") == Some(1) {
                continue;
            }
            // InstallDate is "YYYYMMDD".
            rows.push(row![
                key.string("DisplayName"),
                key.string("DisplayVersion"),
                key.string("Publisher"),
                cim_date(&key.string("InstallDate"))
            ]);
        }
    }
    rows.sort();
    rows.dedup();
    out.table(
        "software/programs",
        "Installed programs",
        &["Name", "Version", "Publisher", "Installed"],
        rows,
    );
}

fn security(out: &mut Out) {
    let registry = |path: &str, value: &str| {
        let v = Key::open(HKEY_LOCAL_MACHINE, path, KEY_WOW64_64KEY).and_then(|k| k.dword(value));
        v.map_or("", |v| if v == 0 { "Disabled" } else { "Enabled" })
            .to_string()
    };
    let mut fields = vec![
        (
            "Secure Boot".to_string(),
            registry(
                "SYSTEM\\CurrentControlSet\\Control\\SecureBoot\\State",
                "UEFISecureBootEnabled",
            ),
        ),
        (
            "User Account Control".to_string(),
            registry(
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System",
                "EnableLUA",
            ),
        ),
    ];
    match query(
        "root\\StandardCimv2",
        "SELECT Name,Enabled FROM MSFT_NetFirewallProfile",
    ) {
        Ok(profiles) => fields.extend(profiles.iter().map(|p| {
            let on = if number(p, "Enabled") == Some(1) {
                "On"
            } else {
                "Off"
            };
            (format!("Firewall ({})", text(p, "Name")), on.to_string())
        })),
        Err(e) => out.note("Firewall profiles", e, ""),
    }

    if is_admin() {
        match query(
            "root\\cimv2\\Security\\MicrosoftTpm",
            "SELECT IsEnabled_InitialValue,SpecVersion,ManufacturerIdTxt FROM Win32_Tpm",
        ) {
            Ok(tpm) => {
                let value = tpm.first().map_or("Not found".to_string(), |t| {
                    format!(
                        "{} {}, enabled: {}",
                        text(t, "ManufacturerIdTxt"),
                        text(t, "SpecVersion"),
                        text(t, "IsEnabled_InitialValue")
                    )
                });
                fields.push(("TPM".into(), value));
            }
            Err(e) => out.note("TPM", e, ""),
        }
        match bitlocker() {
            Ok(volumes) => fields.extend(volumes),
            Err(e) => out.note("BitLocker", e, ""),
        }
    } else {
        fields.push(("TPM".into(), NEEDS_ADMIN.into()));
        fields.push(("BitLocker".into(), NEEDS_ADMIN.into()));
    }
    out.fields("system/security", "Security", fields);

    match WMIConnection::with_namespace_path("root\\SecurityCenter2") {
        Ok(connection) => {
            for (kind, class) in [
                ("Antivirus", "AntiVirusProduct"),
                ("Firewall", "FirewallProduct"),
            ] {
                let products = fetch(
                    &connection,
                    &format!("SELECT displayName,productState FROM {class}"),
                    usize::MAX,
                )
                .unwrap_or_default();
                let rows = products
                    .iter()
                    .map(|p| {
                        let state = number(p, "productState")
                            .map(|s| format!("0x{s:06X}"))
                            .unwrap_or_default();
                        row![text(p, "displayName"), kind, state]
                    })
                    .collect();
                out.table(
                    "system/security-products",
                    "Security products",
                    &["Product", "Type", "State code"],
                    rows,
                );
            }
        }
        // The namespace does not exist on Windows Server.
        Err(e) => out.note("Antivirus and firewall products", e, ""),
    }
}

fn bitlocker() -> Result<Vec<(String, String)>, String> {
    let connection =
        WMIConnection::with_namespace_path("root\\cimv2\\Security\\MicrosoftVolumeEncryption")
            .map_err(|e| e.to_string())?;
    // The provider refuses unencrypted calls.
    connection
        .set_proxy_blanket(AuthLevel::PktPrivacy)
        .map_err(|e| e.to_string())?;
    let volumes = fetch(
        &connection,
        "SELECT DriveLetter,ProtectionStatus FROM Win32_EncryptableVolume",
        usize::MAX,
    )?;
    Ok(volumes
        .iter()
        .filter(|v| !text(v, "DriveLetter").is_empty())
        .map(|v| {
            let status = match number(v, "ProtectionStatus") {
                Some(0) => "Off",
                Some(1) => "On",
                _ => "",
            };
            (
                format!("BitLocker ({})", text(v, "DriveLetter")),
                status.to_string(),
            )
        })
        .collect())
}

fn access(out: &mut Out) {
    if !is_admin() {
        out.note(
            "SATA and USB SMART, TPM, BitLocker, CPU temperature",
            "Not running as administrator",
            "Restart Rigscope as administrator",
        );
    }
    if let Err(why) = pawnio::Reader::open() {
        let unlock = "Install PawnIO from https://pawnio.eu (or `winget install namazso.PawnIO`) and run Rigscope as administrator";
        out.note("CPU temperature", why, unlock);
    }
    out.note(
        "Motherboard fans, voltages and temperatures",
        "Needs per-chip and per-board tables, not in this version",
        "",
    );
    out.note(
        "Memory SPD, XMP/EXPO and timings",
        "Needs SMBus access, not in this version",
        "",
    );
    out.note(
        "AMD and Intel GPU power in watts",
        "Only NVIDIA reports watts on Windows",
        "",
    );
}

const PDH_VALID: [u32; 2] = [0, 1];

struct Pdh {
    query: PDH_HQUERY,
    clock: Option<PDH_HCOUNTER>,
    performance: Option<PDH_HCOUNTER>,
    limit: Option<PDH_HCOUNTER>,
    energy: Option<PDH_HCOUNTER>,
    thermal: Option<PDH_HCOUNTER>,
}

// SAFETY: PDH handles may be used from any thread; `&mut self` keeps calls on one query serial.
unsafe impl Send for Pdh {}

impl Pdh {
    fn new() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: no data source; `query` receives the handle.
        if unsafe { PdhOpenQueryW(None, 0, &mut query) } != 0 {
            return None;
        }
        // English names: the localized ones differ per system language.
        let add = |path: &str| {
            let mut counter = PDH_HCOUNTER::default();
            // SAFETY: the path outlives the call.
            (unsafe { PdhAddEnglishCounterW(query, &HSTRING::from(path), 0, &mut counter) } == 0)
                .then_some(counter)
        };
        let pdh = Self {
            query,
            clock: add("\\Processor Information(*)\\Processor Frequency"),
            performance: add("\\Processor Information(*)\\% Processor Performance"),
            limit: add("\\Processor Information(_Total)\\% Performance Limit"),
            energy: add("\\Energy Meter(*)\\Power"),
            thermal: add("\\Thermal Zone Information(*)\\High Precision Temperature"),
        };
        pdh.collect();
        Some(pdh)
    }

    fn collect(&self) {
        // SAFETY: the query is open.
        unsafe { PdhCollectQueryData(self.query) };
    }

    /// (instance, value) pairs of a counter.
    fn values(counter: Option<PDH_HCOUNTER>) -> Vec<(String, f64)> {
        let Some(counter) = counter else {
            return Vec::new();
        };
        // NOCAP100: without it "% Processor Performance" stops at 100 and boost clocks are lost.
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);
        let (mut bytes, mut count) = (0u32, 0u32);
        // SAFETY: no buffer asks for the size.
        if unsafe { PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, None) }
            != PDH_MORE_DATA
        {
            return Vec::new();
        }
        // u64 for alignment; the names are stored behind the items.
        let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
        let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: the buffer holds `bytes` bytes.
        if unsafe {
            PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, Some(items))
        } != 0
        {
            return Vec::new();
        }
        // SAFETY: PDH wrote `count` items at the start of the buffer.
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        items
            .iter()
            .filter(|i| PDH_VALID.contains(&i.FmtValue.CStatus))
            // SAFETY: szName points into the same buffer; doubleValue is the format we asked for.
            .map(|i| unsafe {
                (
                    i.szName.to_string().unwrap_or_default(),
                    i.FmtValue.Anonymous.doubleValue,
                )
            })
            .collect()
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        // SAFETY: closes the query and its counters.
        unsafe { PdhCloseQuery(self.query) };
    }
}

pub struct Sensors {
    pdh: Option<Pdh>,
    pawnio: Option<pawnio::Reader>,
}

impl Sensors {
    pub fn new() -> Self {
        Self {
            pdh: Pdh::new(),
            pawnio: pawnio::Reader::open().ok(),
        }
    }

    pub fn read(&mut self, out: &mut Vec<Reading>) {
        use ReadingKind::*;
        if let Some(pdh) = &self.pdh {
            pdh.collect();
            // Instances are "group,cpu" plus totals.
            let by_cpu = |counter| {
                let mut v: Vec<((u32, u32), f64)> = Pdh::values(counter)
                    .into_iter()
                    .filter_map(|(name, value)| {
                        let (group, cpu) = name.split_once(',')?;
                        Some(((group.parse().ok()?, cpu.parse().ok()?), value))
                    })
                    .collect();
                v.sort_by_key(|x| x.0);
                v
            };
            let performance: HashMap<_, _> = by_cpu(pdh.performance).into_iter().collect();
            for (n, (cpu, base)) in by_cpu(pdh.clock).into_iter().enumerate() {
                if let Some(p) = performance.get(&cpu).filter(|p| **p > 0.0) {
                    reading(
                        out,
                        format!("cpu/clock/{n}"),
                        format!("CPU thread {n} clock"),
                        Clock,
                        base * p / 100.0,
                    );
                }
            }
            if let Some((_, percent)) = Pdh::values(pdh.limit).first() {
                reading(out, "cpu/limit", "CPU performance limit", Load, *percent);
            }
            // Windows 11 on bare metal: RAPL package power in mW, no driver needed.
            let packages = Pdh::values(pdh.energy)
                .into_iter()
                .filter(|(n, _)| n.starts_with("RAPL_Package") && n.ends_with("_PKG"));
            for (i, (_, mw)) in packages.filter(|p| p.1 > 0.0).enumerate() {
                let id = if i == 0 {
                    "cpu/power/package".to_string()
                } else {
                    format!("cpu/power/package#{}", i + 1)
                };
                reading(out, id, "CPU package power", Power, mw / 1000.0);
            }
            for (n, (zone, tenths)) in Pdh::values(pdh.thermal).into_iter().enumerate() {
                let celsius = tenths / 10.0 - 273.15;
                // Many boards return a constant 301.0 K.
                if tenths != 3010.0 && (1.0..125.0).contains(&celsius) {
                    reading(
                        out,
                        format!("acpi/temp/{n}"),
                        format!("ACPI zone {zone}"),
                        Temperature,
                        celsius,
                    );
                }
            }
        }
        if let Some(pawnio) = &mut self.pawnio {
            pawnio.read(out);
        }
    }
}
