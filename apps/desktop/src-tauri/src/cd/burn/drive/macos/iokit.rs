//! The parts of IOKit's SCSITaskLib we use, as safe wrappers.
//!
//! macOS hands out optical drives through two COM-style interfaces: one with a fixed set of
//! read-only commands anyone may send ([`Drive::query`]), and one that sends any command but only
//! while we have the drive to ourselves ([`Drive::obtain_exclusive`]).
//! See `IOKit/scsi/SCSITaskLib.h`; the structs below must match it field for field.

use std::ffi::{c_char, c_void};
use std::ptr::NonNull;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSDictionary, NSNumber, NSString};

pub type IOReturn = i32;
type IoObject = u32;
type Uuid = [u8; 16];

pub const SUCCESS: IOReturn = 0;
pub const NO_DEVICE: IOReturn = io_error(0x2C0);
pub const EXCLUSIVE_ACCESS: IOReturn = io_error(0x2C5);
pub const BUSY: IOReturn = io_error(0x2D5);
pub const TIMEOUT: IOReturn = io_error(0x2D6);
pub const OFFLINE: IOReturn = io_error(0x2D7);
pub const NOT_ATTACHED: IOReturn = io_error(0x2D9);

/// An error of IOKit's common subsystem (`iokit_common_err`).
const fn io_error(code: u32) -> IOReturn {
    (0xE000_0000 | code) as IOReturn
}

/// `SCSIServiceResponse`: the drive answered.
pub const TASK_COMPLETE: u32 = 2;

/// Length of `SCSI_Sense_Data`.
pub const SENSE_LEN: usize = 18;

const MMC_USER_CLIENT_TYPE: Uuid = [
    0x97, 0xAB, 0xCF, 0x2C, 0x23, 0xCC, 0x11, 0xD5, 0xA0, 0xE8, 0x00, 0x30, 0x65, 0x70, 0x48, 0x66,
];
const PLUG_IN_INTERFACE: Uuid = [
    0xC2, 0x44, 0xE8, 0x58, 0x10, 0x9C, 0x11, 0xD4, 0x91, 0xD4, 0x00, 0x50, 0xE4, 0xC6, 0x42, 0x6F,
];
const MMC_DEVICE_INTERFACE: Uuid = [
    0x1F, 0x65, 0x11, 0x06, 0x23, 0xCC, 0x11, 0xD5, 0xBB, 0xDB, 0x00, 0x30, 0x65, 0x70, 0x48, 0x66,
];

/// `CFUUIDBytes`, which is passed by value.
#[repr(C)]
#[derive(Clone, Copy)]
struct UuidBytes([u8; 16]);

type Unused = *const c_void;
type This = *mut c_void;

#[repr(C)]
struct Unknown {
    reserved: *mut c_void,
    query_interface: unsafe extern "C" fn(This, UuidBytes, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "C" fn(This) -> u32,
    release: unsafe extern "C" fn(This) -> u32,
    version: u16,
    revision: u16,
}

type TaskStatus = u32;
type Sense = [u8; SENSE_LEN];

#[repr(C)]
struct MmcDevice {
    unknown: Unknown,
    inquiry: Unused,
    test_unit_ready: unsafe extern "C" fn(This, *mut TaskStatus, *mut Sense) -> IOReturn,
    get_performance: Unused,
    get_configuration: unsafe extern "C" fn(
        This,
        u8,
        u16,
        *mut c_void,
        u16,
        *mut TaskStatus,
        *mut Sense,
    ) -> IOReturn,
    mode_sense_10: Unused,
    set_write_parameters_mode_page: Unused,
    get_tray_state: Unused,
    set_tray_state: Unused,
    read_table_of_contents: unsafe extern "C" fn(
        This,
        u8,
        u8,
        u8,
        *mut c_void,
        u16,
        *mut TaskStatus,
        *mut Sense,
    ) -> IOReturn,
    read_disc_information:
        unsafe extern "C" fn(This, *mut c_void, u16, *mut TaskStatus, *mut Sense) -> IOReturn,
    read_track_information: Unused,
    read_dvd_structure: Unused,
    get_task_device: unsafe extern "C" fn(This) -> *mut *const TaskDevice,
    get_performance_v2: unsafe extern "C" fn(
        This,
        u8,
        u32,
        u16,
        u8,
        *mut c_void,
        u16,
        *mut TaskStatus,
        *mut Sense,
    ) -> IOReturn,
    // More follows, which we don't use.
}

#[repr(C)]
struct TaskDevice {
    unknown: Unknown,
    is_exclusive_access_available: unsafe extern "C" fn(This) -> u8,
    add_callback_dispatcher: Unused,
    remove_callback_dispatcher: Unused,
    obtain_exclusive_access: unsafe extern "C" fn(This) -> IOReturn,
    release_exclusive_access: unsafe extern "C" fn(This) -> IOReturn,
    create_task: unsafe extern "C" fn(This) -> *mut *const Task,
}

/// `IOAddressRange`.
#[repr(C)]
struct Segment {
    address: u64,
    length: u64,
}

#[repr(C)]
struct Task {
    unknown: Unknown,
    is_active: Unused,
    set_attribute: Unused,
    get_attribute: Unused,
    set_cdb: unsafe extern "C" fn(This, *const u8, u8) -> IOReturn,
    get_cdb_size: Unused,
    get_cdb: Unused,
    set_scatter_gather: unsafe extern "C" fn(This, *mut Segment, u8, u64, u8) -> IOReturn,
    set_timeout: unsafe extern "C" fn(This, u32) -> IOReturn,
    get_timeout: Unused,
    set_callback: Unused,
    execute_async: Unused,
    execute_sync: unsafe extern "C" fn(This, *mut Sense, *mut TaskStatus, *mut u64) -> IOReturn,
    abort: Unused,
    get_service_response: unsafe extern "C" fn(This, *mut u32) -> IOReturn,
    // More follows, which we don't use.
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceGetMatchingServices(
        main_port: u32,
        matching: *mut c_void,
        existing: *mut IoObject,
    ) -> IOReturn;
    fn IOIteratorNext(iterator: IoObject) -> IoObject;
    fn IOObjectRelease(object: IoObject) -> IOReturn;
    fn IORegistryEntryGetRegistryEntryID(entry: IoObject, id: *mut u64) -> IOReturn;
    fn IORegistryEntryInPlane(entry: IoObject, plane: *const c_char) -> i32;
    fn IORegistryEntrySearchCFProperty(
        entry: IoObject,
        plane: *const c_char,
        key: *const c_void,
        allocator: *const c_void,
        options: u32,
    ) -> *mut c_void;
    fn IOCreatePlugInInterfaceForService(
        service: IoObject,
        plug_in_type: *const c_void,
        interface_type: *const c_void,
        interface: *mut *mut *const Unknown,
        score: *mut i32,
    ) -> IOReturn;
    fn IODestroyPlugInInterface(interface: *mut *const Unknown) -> IOReturn;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFUUIDCreateFromUUIDBytes(allocator: *const c_void, bytes: UuidBytes) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

const SERVICE_PLANE: *const c_char = c"IOService".as_ptr();
const ITERATE_CHILDREN: u32 = 1;
const ITERATE_PARENTS: u32 = 1 | 2;

/// A drive's node in the I/O registry. It stays the same while the drive is plugged in, unlike
/// the drive's BSD name.
pub struct Service(IoObject);

impl Drop for Service {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}

impl Service {
    /// Every CD writer that is plugged in.
    pub fn writers() -> Vec<Self> {
        let category = NSDictionary::from_slices::<NSString>(
            &[&*NSString::from_str("SCSITaskDeviceCategory")],
            &[&*NSString::from_str("SCSITaskAuthoringDevice")],
        );
        let matching = NSDictionary::from_slices::<NSString>(
            &[&*NSString::from_str("IOPropertyMatch")],
            &[&*category],
        );
        let mut services = 0;
        // Takes over our reference to the dictionary.
        let found = unsafe {
            IOServiceGetMatchingServices(0, Retained::into_raw(matching).cast(), &mut services)
        };
        if found != SUCCESS || services == 0 {
            return Vec::new();
        }
        let services = Self(services);
        std::iter::from_fn(|| match unsafe { IOIteratorNext(services.0) } {
            0 => None,
            service => Some(Self(service)),
        })
        .collect()
    }

    /// The name of the disc in the drive. `None` without a disc, while someone has the drive to
    /// themselves, and for a moment after either.
    pub fn bsd_name(&self) -> Option<String> {
        self.property("BSD Name", ITERATE_CHILDREN)?
            .downcast::<NSString>()
            .ok()
            .map(|name| name.to_string())
    }

    /// Most bytes one write may carry, if the drive's bus has a limit.
    pub fn max_write_bytes(&self) -> Option<usize> {
        self.property("IOMaximumByteCountWrite", ITERATE_PARENTS)?
            .downcast::<NSNumber>()
            .ok()
            .and_then(|limit| usize::try_from(limit.as_u64()).ok())
            .filter(|&limit| limit > 0)
    }

    /// Tells this drive from every other until it is unplugged. Never used twice.
    pub fn id(&self) -> Option<u64> {
        let mut id = 0;
        let result = unsafe { IORegistryEntryGetRegistryEntryID(self.0, &mut id) };
        (result == SUCCESS).then_some(id)
    }

    /// Whether the drive is still plugged in.
    pub fn is_present(&self) -> bool {
        unsafe { IORegistryEntryInPlane(self.0, SERVICE_PLANE) != 0 }
    }

    fn property(&self, key: &str, options: u32) -> Option<Retained<AnyObject>> {
        let key = NSString::from_str(key);
        unsafe {
            let value = IORegistryEntrySearchCFProperty(
                self.0,
                SERVICE_PLANE,
                Retained::as_ptr(&key).cast(),
                std::ptr::null(),
                options,
            );
            Retained::from_raw(value.cast())
        }
    }
}

/// An owned interface: a pointer to a pointer to its function table.
struct Interface<T>(NonNull<*const T>);

impl<T> Interface<T> {
    fn this(&self) -> This {
        self.0.as_ptr().cast()
    }

    fn table(&self) -> &T {
        unsafe { &**self.0.as_ptr() }
    }
}

impl<T> Drop for Interface<T> {
    fn drop(&mut self) {
        // Every table starts with IUnknown's.
        let unknown = unsafe { &**self.0.as_ptr().cast::<*const Unknown>() };
        unsafe { (unknown.release)(self.this()) };
    }
}

struct PlugIn(NonNull<*const Unknown>);

impl Drop for PlugIn {
    fn drop(&mut self) {
        unsafe { IODestroyPlugInInterface(self.0.as_ptr()) };
    }
}

/// Data that travels with a raw command.
pub enum Transfer<'a> {
    None,
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

/// How a command ended, as macOS reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completion {
    pub result: IOReturn,
    /// `SCSIServiceResponse`.
    pub response: u32,
    /// `SCSITaskStatus`. What it means depends on `response`.
    pub status: u32,
    pub sense: [u8; SENSE_LEN],
    pub transferred: usize,
}

/// An open drive.
pub struct Drive {
    // Dropped in this order.
    tasks: Interface<TaskDevice>,
    mmc: Interface<MmcDevice>,
    _plug_in: PlugIn,
    pub service: Service,
}

// The interfaces may be used from any thread, one at a time, which `&mut self` ensures.
unsafe impl Send for Drive {}

impl Drive {
    pub fn open(service: Service) -> Result<Self, IOReturn> {
        let mut plug_in: *mut *const Unknown = std::ptr::null_mut();
        let mut score = 0;
        let result = unsafe {
            let client =
                CFUUIDCreateFromUUIDBytes(std::ptr::null(), UuidBytes(MMC_USER_CLIENT_TYPE));
            let interface =
                CFUUIDCreateFromUUIDBytes(std::ptr::null(), UuidBytes(PLUG_IN_INTERFACE));
            let result = IOCreatePlugInInterfaceForService(
                service.0,
                client,
                interface,
                &mut plug_in,
                &mut score,
            );
            CFRelease(client);
            CFRelease(interface);
            result
        };
        if result != SUCCESS {
            return Err(result);
        }
        let plug_in = PlugIn(NonNull::new(plug_in).ok_or(NO_DEVICE)?);
        let mut mmc: *mut c_void = std::ptr::null_mut();
        unsafe {
            ((**plug_in.0.as_ptr()).query_interface)(
                plug_in.0.as_ptr().cast(),
                UuidBytes(MMC_DEVICE_INTERFACE),
                &mut mmc,
            );
        }
        let mmc = Interface::<MmcDevice>(NonNull::new(mmc.cast()).ok_or(NO_DEVICE)?);
        let tasks = unsafe { (mmc.table().get_task_device)(mmc.this()) };
        let tasks = Interface(NonNull::new(tasks).ok_or(NO_DEVICE)?);
        Ok(Self {
            tasks,
            mmc,
            _plug_in: plug_in,
            service,
        })
    }

    /// Take the drive away from everyone else, macOS included. Fails with [`BUSY`] while a
    /// volume on the disc is mounted, and with [`EXCLUSIVE_ACCESS`] when another program was first.
    pub fn obtain_exclusive(&mut self) -> IOReturn {
        unsafe { (self.tasks.table().obtain_exclusive_access)(self.tasks.this()) }
    }

    /// Whether another program has the drive to itself.
    pub fn is_taken(&mut self) -> bool {
        unsafe { (self.tasks.table().is_exclusive_access_available)(self.tasks.this()) == 0 }
    }

    pub fn release_exclusive(&mut self) -> IOReturn {
        unsafe { (self.tasks.table().release_exclusive_access)(self.tasks.this()) }
    }

    /// Send any command and wait for it. Needs exclusive access. `data` must be 4-byte aligned.
    pub fn execute(
        &mut self,
        cdb: &[u8],
        data: Transfer<'_>,
        timeout: Duration,
    ) -> Result<Completion, IOReturn> {
        const NO_DATA: u8 = 0;
        const TO_DRIVE: u8 = 1;
        const FROM_DRIVE: u8 = 2;
        let (address, length, direction) = match data {
            Transfer::None => (0, 0, NO_DATA),
            Transfer::In(buf) => (buf.as_mut_ptr() as u64, buf.len() as u64, FROM_DRIVE),
            Transfer::Out(buf) => (buf.as_ptr() as u64, buf.len() as u64, TO_DRIVE),
        };
        // Zero would mean "wait forever".
        let timeout = u32::try_from(timeout.as_millis())
            .unwrap_or(u32::MAX)
            .max(1);
        let mut segment = Segment { address, length };
        let mut completion = Completion {
            result: SUCCESS,
            response: 0,
            status: 0xFF,
            sense: [0; SENSE_LEN],
            transferred: 0,
        };
        let mut transferred = 0u64;

        let check = |result: IOReturn| match result {
            SUCCESS => Ok(()),
            error => Err(error),
        };
        unsafe {
            let task = (self.tasks.table().create_task)(self.tasks.this());
            let task = Interface(NonNull::new(task).ok_or(NO_DEVICE)?);
            let calls = task.table();
            check((calls.set_cdb)(task.this(), cdb.as_ptr(), cdb.len() as u8))?;
            if direction != NO_DATA {
                check((calls.set_scatter_gather)(
                    task.this(),
                    &mut segment,
                    1,
                    length,
                    direction,
                ))?;
            }
            check((calls.set_timeout)(task.this(), timeout))?;
            completion.result = (calls.execute_sync)(
                task.this(),
                &mut completion.sense,
                &mut completion.status,
                &mut transferred,
            );
            (calls.get_service_response)(task.this(), &mut completion.response);
        }
        completion.transferred = transferred as usize;
        Ok(completion)
    }

    /// Send one of the read-only commands macOS lets anyone send, next to whoever is using the
    /// drive. `None` if `cdb` isn't one of them. The bytes transferred are not known.
    pub fn query(&mut self, cdb: &[u8], buf: &mut [u8]) -> Option<Completion> {
        let mut completion = Completion {
            result: SUCCESS,
            response: TASK_COMPLETE,
            status: 0,
            sense: [0; SENSE_LEN],
            transferred: buf.len(),
        };
        let (status, sense) = (&mut completion.status, &mut completion.sense);
        let length = u16::try_from(buf.len()).ok()?;
        let data = buf.as_mut_ptr().cast();
        let (this, calls) = (self.mmc.this(), self.mmc.table());
        completion.result = unsafe {
            match *cdb {
                [0x00, ..] => (calls.test_unit_ready)(this, status, sense),
                [0x43, msf, format, _, _, _, track, ..] => (calls.read_table_of_contents)(
                    this,
                    msf >> 1 & 1,
                    format & 0x0F,
                    track,
                    data,
                    length,
                    status,
                    sense,
                ),
                [0x46, rt, first_high, first_low, ..] => (calls.get_configuration)(
                    this,
                    rt & 0x03,
                    u16::from_be_bytes([first_high, first_low]),
                    data,
                    length,
                    status,
                    sense,
                ),
                [0x51, ..] => (calls.read_disc_information)(this, data, length, status, sense),
                [0xAC, data_type, a, b, c, d, _, _, max_high, max_low, kind, ..] => (calls
                    .get_performance_v2)(
                    this,
                    data_type & 0x1F,
                    u32::from_be_bytes([a, b, c, d]),
                    u16::from_be_bytes([max_high, max_low]),
                    kind,
                    data,
                    length,
                    status,
                    sense,
                ),
                _ => return None,
            }
        };
        Some(completion)
    }
}
