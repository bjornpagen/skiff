//! CoreAudio Process Tap, ObjC `CATapDescription`, and CoreFoundation aggregate-device FFI.

use super::audiotoolbox_ffi::AudioStreamBasicDescription;
use std::ffi::{c_char, c_void};

pub(crate) type OSStatus = i32;
pub(crate) type AudioObjectID = u32;
pub(crate) type AudioDeviceIOProcID = *mut c_void;
pub(crate) type CFTypeRef = *const c_void;
pub(crate) type CFStringRef = *const c_void;
pub(crate) type CFNumberRef = *const c_void;
pub(crate) type CFArrayRef = *const c_void;
pub(crate) type CFDictionaryRef = *const c_void;

pub(crate) const NO_ERR: OSStatus = 0;
const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
const K_AUDIO_OBJECT_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
const K_AUDIO_OBJECT_ELEMENT_MAIN: u32 = 0;
const K_PROP_TRANSLATE_PID: u32 = u32::from_be_bytes(*b"id2p");
const K_PROP_TAP_UID: u32 = u32::from_be_bytes(*b"tuid");
const K_PROP_TAP_FORMAT: u32 = u32::from_be_bytes(*b"tfmt");
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT32_TYPE: isize = 3;

#[repr(C)]
struct AudioObjectPropertyAddress {
    m_selector: u32,
    m_scope: u32,
    m_element: u32,
}

#[repr(C)]
pub(crate) struct CoreAudioBuffer {
    pub m_number_channels: u32,
    pub m_data_byte_size: u32,
    pub m_data: *mut c_void,
}

#[repr(C)]
pub(crate) struct CoreAudioBufferList {
    pub m_number_buffers: u32,
    pub m_buffers: [CoreAudioBuffer; 1],
}

pub(crate) type AudioDeviceIOProc = unsafe extern "C" fn(
    in_device: AudioObjectID,
    in_now: *const c_void,
    in_input_data: *const CoreAudioBufferList,
    in_input_time: *const c_void,
    out_output_data: *mut CoreAudioBufferList,
    in_output_time: *const c_void,
    in_client_data: *mut c_void,
) -> OSStatus;

extern "C" {
    fn AudioObjectGetPropertyData(
        in_object_id: AudioObjectID,
        in_address: *const AudioObjectPropertyAddress,
        in_qualifier_data_size: u32,
        in_qualifier_data: *const c_void,
        io_data_size: *mut u32,
        out_data: *mut c_void,
    ) -> OSStatus;
    fn AudioHardwareCreateProcessTap(
        in_description: *mut c_void,
        out_tap_id: *mut AudioObjectID,
    ) -> OSStatus;
    pub(crate) fn AudioHardwareDestroyProcessTap(in_tap_id: AudioObjectID) -> OSStatus;
    fn AudioHardwareCreateAggregateDevice(
        in_description: CFDictionaryRef,
        out_device_id: *mut AudioObjectID,
    ) -> OSStatus;
    pub(crate) fn AudioHardwareDestroyAggregateDevice(in_device_id: AudioObjectID) -> OSStatus;
    pub(crate) fn AudioDeviceCreateIOProcID(
        in_device: AudioObjectID,
        in_proc: AudioDeviceIOProc,
        in_client_data: *mut c_void,
        out_io_proc_id: *mut AudioDeviceIOProcID,
    ) -> OSStatus;
    pub(crate) fn AudioDeviceDestroyIOProcID(
        in_device: AudioObjectID,
        in_io_proc_id: AudioDeviceIOProcID,
    ) -> OSStatus;
    pub(crate) fn AudioDeviceStart(
        in_device: AudioObjectID,
        in_proc_id: AudioDeviceIOProcID,
    ) -> OSStatus;
    pub(crate) fn AudioDeviceStop(
        in_device: AudioObjectID,
        in_proc_id: AudioDeviceIOProcID,
    ) -> OSStatus;

    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);

    fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external: u8,
    ) -> CFStringRef;
    fn CFNumberCreate(
        allocator: CFTypeRef,
        the_type: isize,
        value_ptr: *const c_void,
    ) -> CFNumberRef;
    fn CFArrayCreate(
        allocator: CFTypeRef,
        values: *const CFTypeRef,
        num_values: isize,
        callbacks: *const c_void,
    ) -> CFArrayRef;
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    pub(crate) fn CFRelease(cf: CFTypeRef);
    static kCFTypeArrayCallBacks: c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
}

/// RAII Objective-C autorelease pool guard preventing leaks on non-Cocoa worker threads.
struct AutoreleasePool(*mut c_void);

impl AutoreleasePool {
    unsafe fn push() -> Self {
        Self(objc_autoreleasePoolPush())
    }
}

impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        // SAFETY: paired 1:1 with `objc_autoreleasePoolPush` on the same thread.
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

pub(crate) fn translate_self_pid() -> Result<AudioObjectID, String> {
    let mut pid: i32 = std::process::id() as i32;
    let addr = AudioObjectPropertyAddress {
        m_selector: K_PROP_TRANSLATE_PID,
        m_scope: K_AUDIO_OBJECT_SCOPE_GLOBAL,
        m_element: K_AUDIO_OBJECT_ELEMENT_MAIN,
    };
    let mut proc_obj: AudioObjectID = 0;
    let mut size = std::mem::size_of::<AudioObjectID>() as u32;
    // SAFETY: queries system object property translating PID to process AudioObjectID.
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            std::mem::size_of::<i32>() as u32,
            (&mut pid as *mut i32).cast(),
            &mut size,
            (&mut proc_obj as *mut AudioObjectID).cast(),
        )
    };
    if status != NO_ERR {
        return Err(format!("TranslatePIDToProcessObject failed: {status}"));
    }
    Ok(proc_obj)
}

pub(crate) fn create_global_stereo_tap_excluding(
    self_obj: AudioObjectID,
) -> Result<AudioObjectID, String> {
    type MsgId = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type MsgU32 = unsafe extern "C" fn(*mut c_void, *mut c_void, u32) -> *mut c_void;
    type MsgObj = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
    type MsgBool = unsafe extern "C" fn(*mut c_void, *mut c_void, i8);
    type MsgInt = unsafe extern "C" fn(*mut c_void, *mut c_void, isize);
    type MsgVoid = unsafe extern "C" fn(*mut c_void, *mut c_void);

    // SAFETY: typed `objc_msgSend` signatures matching Foundation / CoreAudio headers,
    // wrapped in an autorelease pool so temporary `NSNumber`/`NSArray` objects are drained.
    unsafe {
        let _pool = AutoreleasePool::push();
        let cls_num = objc_getClass(c"NSNumber".as_ptr());
        let cls_arr = objc_getClass(c"NSArray".as_ptr());
        let cls_desc = objc_getClass(c"CATapDescription".as_ptr());
        if cls_num.is_null() || cls_arr.is_null() || cls_desc.is_null() {
            return Err("CoreAudio CATapDescription unavailable (requires macOS 14.2+)".into());
        }
        let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
        let send_u32: MsgU32 = std::mem::transmute(objc_msgSend as *const ());
        let send_obj: MsgObj = std::mem::transmute(objc_msgSend as *const ());
        let send_bool: MsgBool = std::mem::transmute(objc_msgSend as *const ());
        let send_int: MsgInt = std::mem::transmute(objc_msgSend as *const ());
        let send_void: MsgVoid = std::mem::transmute(objc_msgSend as *const ());

        let num = send_u32(
            cls_num,
            sel_registerName(c"numberWithUnsignedInt:".as_ptr()),
            self_obj,
        );
        let exclude = if self_obj != 0 && !num.is_null() {
            send_obj(cls_arr, sel_registerName(c"arrayWithObject:".as_ptr()), num)
        } else {
            send_id(cls_arr, sel_registerName(c"array".as_ptr()))
        };
        let raw = send_id(cls_desc, sel_registerName(c"alloc".as_ptr()));
        let desc = send_obj(
            raw,
            sel_registerName(c"initStereoGlobalTapButExcludeProcesses:".as_ptr()),
            exclude,
        );
        if desc.is_null() {
            return Err("CATapDescription init failed".into());
        }
        send_bool(desc, sel_registerName(c"setPrivate:".as_ptr()), 1);
        send_int(desc, sel_registerName(c"setMuteBehavior:".as_ptr()), 0);

        let mut tap_id: AudioObjectID = 0;
        let status = AudioHardwareCreateProcessTap(desc, &mut tap_id);
        send_void(desc, sel_registerName(c"release".as_ptr()));
        if status != NO_ERR || tap_id == 0 {
            return Err(format!("AudioHardwareCreateProcessTap failed: {status}"));
        }
        Ok(tap_id)
    }
}

pub(crate) fn read_tap_uid(tap_id: AudioObjectID) -> Result<CFStringRef, String> {
    let addr = AudioObjectPropertyAddress {
        m_selector: K_PROP_TAP_UID,
        m_scope: K_AUDIO_OBJECT_SCOPE_GLOBAL,
        m_element: K_AUDIO_OBJECT_ELEMENT_MAIN,
    };
    let mut uid: CFStringRef = std::ptr::null();
    let mut size = std::mem::size_of::<CFStringRef>() as u32;
    // SAFETY: reads retained CFStringRef UID of `tap_id`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            tap_id,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            (&mut uid as *mut CFStringRef).cast(),
        )
    };
    if status != NO_ERR || uid.is_null() {
        return Err(format!("read kAudioTapPropertyUID failed: {status}"));
    }
    Ok(uid)
}

pub(crate) fn read_tap_format(
    tap_id: AudioObjectID,
) -> Result<AudioStreamBasicDescription, String> {
    let addr = AudioObjectPropertyAddress {
        m_selector: K_PROP_TAP_FORMAT,
        m_scope: K_AUDIO_OBJECT_SCOPE_GLOBAL,
        m_element: K_AUDIO_OBJECT_ELEMENT_MAIN,
    };
    // SAFETY: plain POD struct zero-initialized before output.
    let mut asbd: AudioStreamBasicDescription = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            tap_id,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            (&mut asbd as *mut AudioStreamBasicDescription).cast(),
        )
    };
    if status != NO_ERR {
        return Err(format!("read kAudioTapPropertyFormat failed: {status}"));
    }
    Ok(asbd)
}

fn cf_str(s: &str) -> CFStringRef {
    // SAFETY: valid UTF-8 slice; returned CFStringRef must be released with `CFRelease`.
    unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            s.as_ptr(),
            s.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
            0,
        )
    }
}

fn cf_i32(val: i32) -> CFNumberRef {
    // SAFETY: valid `i32` pointer matching `kCFNumberSInt32Type`; released with `CFRelease`.
    unsafe {
        CFNumberCreate(
            std::ptr::null(),
            K_CF_NUMBER_SINT32_TYPE,
            (&val as *const i32).cast(),
        )
    }
}

pub(crate) fn create_tap_aggregate_device(tap_uid: CFStringRef) -> Result<AudioObjectID, String> {
    let uid_str = format!("skiff.process-tap.aggregate.{}", std::process::id());
    // SAFETY: balanced CoreFoundation allocations and `CFRelease` calls.
    // CoreAudio `kAudioAggregateDeviceIsPrivateKey` and `kAudioSubTapDriftCompensationKey`
    // require `CFNumber` (not `CFBoolean`).
    unsafe {
        let k_uid = cf_str("uid");
        let k_name = cf_str("name");
        let k_private = cf_str("private");
        let k_taps = cf_str("taps");
        let k_drift = cf_str("drift");
        let v_uid = cf_str(&uid_str);
        let v_name = cf_str("skiff Desktop Audio Tap");
        let v_one = cf_i32(1);

        let sub_keys = [k_uid, k_drift];
        let sub_vals = [tap_uid, v_one];
        let sub_tap = CFDictionaryCreate(
            std::ptr::null(),
            sub_keys.as_ptr(),
            sub_vals.as_ptr(),
            2,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        let tap_list = CFArrayCreate(std::ptr::null(), &sub_tap, 1, &kCFTypeArrayCallBacks);

        let keys = [k_uid, k_name, k_private, k_taps];
        let vals = [v_uid, v_name, v_one, tap_list];
        let desc = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            4,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );

        let mut device_id: AudioObjectID = 0;
        let status = AudioHardwareCreateAggregateDevice(desc, &mut device_id);
        for obj in [
            desc, tap_list, sub_tap, v_one, v_name, v_uid, k_drift, k_taps, k_private, k_name,
            k_uid,
        ] {
            if !obj.is_null() {
                CFRelease(obj);
            }
        }
        if status != NO_ERR || device_id == 0 {
            return Err(format!(
                "AudioHardwareCreateAggregateDevice failed: {status}"
            ));
        }
        Ok(device_id)
    }
}
