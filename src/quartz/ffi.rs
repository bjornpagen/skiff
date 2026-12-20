//! Minimal, header-verified FFI bindings to macOS CoreGraphics, CoreFoundation,
//! CoreVideo, CoreMedia, ScreenCaptureKit, AppKit, ApplicationServices, IOKit,
//! Objective-C runtime, libdispatch, and Clang Blocks.
//!
//! All constants, selectors, and ABI layouts are verified against `MacOSX27.2.sdk`
//! (`CGEventTypes.h`, `IOLLEvent.h`, `SCStream.h`, `CVPixelBuffer.h`, `CMTime.h`,
//! `IOHIDUserDevice.h`, `NSPasteboard.h`, `NSCursor.h`, `Block.h`).

#![allow(non_upper_case_globals, non_snake_case, dead_code)]

use parking_lot::Mutex;
use std::ffi::{c_char, c_void, CStr};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Core types & geometry

pub type Boolean = u8;
pub type OSStatus = i32;
pub type IOReturn = i32;
pub type CFTypeRef = *const c_void;
pub type CFTypeID = usize;
pub type CFStringRef = *const c_void;
pub type CFArrayRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type CFDataRef = *const c_void;
pub type CFNumberRef = *const c_void;
pub type CGDirectDisplayID = u32;
pub type CGDisplayModeRef = *mut c_void;
pub type CGDisplayConfigRef = *mut c_void;
pub type CGEventRef = *mut c_void;
pub type CGEventSourceRef = *mut c_void;
pub type CGImageRef = *const c_void;
pub type CGContextRef = *mut c_void;
pub type CGColorSpaceRef = *mut c_void;
pub type CVPixelBufferRef = *mut c_void;
pub type CVReturn = i32;
pub type CMSampleBufferRef = *const c_void;
pub type DispatchQueueRef = *mut c_void;
pub type Id = *mut c_void;
pub type Class = *mut c_void;
pub type Sel = *mut c_void;
pub type Ivar = *mut c_void;
pub type Protocol = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

/// CoreMedia `CMTime` (exact layout from `CoreMedia/CMTime.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CMTime {
    pub value: i64,
    pub timescale: i32,
    pub flags: u32,
    pub epoch: i64,
}

pub const kCMTimeFlags_Valid: u32 = 1 << 0;

impl CMTime {
    pub const fn make(value: i64, timescale: i32) -> Self {
        Self {
            value,
            timescale,
            flags: kCMTimeFlags_Valid,
            epoch: 0,
        }
    }
}

/// Objective-C `objc_super` struct for `objc_msgSendSuper`.
#[repr(C)]
pub struct ObjcSuper {
    pub receiver: Id,
    pub super_class: Class,
}

// ---------------------------------------------------------------------------
// CoreFoundation constants & FFI

pub const kCFStringEncodingUTF8: u32 = 0x0800_0100;
pub const kCFNumberSInt32Type: isize = 3;
pub const kCFNumberSInt64Type: isize = 4;
pub const kCFNumberDoubleType: isize = 13;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    pub fn CFDictionaryGetTypeID() -> CFTypeID;
    pub fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
    pub fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: isize) -> *const c_void;
    pub fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    pub fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    pub fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external: Boolean,
    ) -> CFStringRef;
    pub fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> Boolean;
    pub fn CFStringGetLength(the_string: CFStringRef) -> isize;
    pub fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    pub fn CFNumberCreate(
        allocator: CFTypeRef,
        the_type: isize,
        value_ptr: *const c_void,
    ) -> CFNumberRef;
    pub fn CFNumberGetValue(number: CFTypeRef, the_type: isize, value_ptr: *mut c_void) -> Boolean;
    pub fn CFDataCreate(allocator: CFTypeRef, bytes: *const u8, length: isize) -> CFDataRef;
    pub fn CFDataGetBytePtr(the_data: CFDataRef) -> *const u8;
    pub fn CFDataGetLength(the_data: CFDataRef) -> isize;

    pub static kCFBooleanTrue: CFTypeRef;
    pub static kCFBooleanFalse: CFTypeRef;
    pub static kCFTypeDictionaryKeyCallBacks: c_void;
    pub static kCFTypeDictionaryValueCallBacks: c_void;
}

// ---------------------------------------------------------------------------
// CoreGraphics constants (`CGEventTypes.h`, `CGImage.h`, `CGDisplayConfiguration.h`)
// and IOKit low-level event constants (`IOLLEvent.h`)

pub const kCGHIDEventTap: u32 = 0;
pub const kCGEventSourceStatePrivate: i32 = -1;
pub const kCGEventSourceStateCombinedSessionState: i32 = 0;
pub const kCGEventSourceStateHIDSystemState: i32 = 1;

// CGEventType
pub const kCGEventNull: u32 = 0;
pub const kCGEventLeftMouseDown: u32 = 1;
pub const kCGEventLeftMouseUp: u32 = 2;
pub const kCGEventRightMouseDown: u32 = 3;
pub const kCGEventRightMouseUp: u32 = 4;
pub const kCGEventMouseMoved: u32 = 5;
pub const kCGEventLeftMouseDragged: u32 = 6;
pub const kCGEventRightMouseDragged: u32 = 7;
pub const kCGEventKeyDown: u32 = 10;
pub const kCGEventKeyUp: u32 = 11;
pub const kCGEventFlagsChanged: u32 = 12;
pub const kCGEventScrollWheel: u32 = 22;
pub const kCGEventTabletPointer: u32 = 23;
pub const kCGEventTabletProximity: u32 = 24;
pub const kCGEventOtherMouseDown: u32 = 25;
pub const kCGEventOtherMouseUp: u32 = 26;
pub const kCGEventOtherMouseDragged: u32 = 27;

// CGMouseButton
pub const kCGMouseButtonLeft: u32 = 0;
pub const kCGMouseButtonRight: u32 = 1;
pub const kCGMouseButtonCenter: u32 = 2;

// CGEventMouseSubtype (`kCGMouseEventSubtype = 7`)
pub const kCGEventMouseSubtypeDefault: i64 = 0;
pub const kCGEventMouseSubtypeTabletPoint: i64 = 1;
pub const kCGEventMouseSubtypeTabletProximity: i64 = 2;

// CGScrollEventUnit
pub const kCGScrollEventUnitPixel: u32 = 0;
pub const kCGScrollEventUnitLine: u32 = 1;

// CGScrollPhase
pub const kCGScrollPhaseBegan: i64 = 1;
pub const kCGScrollPhaseChanged: i64 = 2;
pub const kCGScrollPhaseEnded: i64 = 4;
pub const kCGScrollPhaseCancelled: i64 = 8;

// CGEventField — Mouse, Keyboard, Scroll
pub const kCGMouseEventNumber: u32 = 0;
pub const kCGMouseEventClickState: u32 = 1;
pub const kCGMouseEventButtonNumber: u32 = 3;
pub const kCGMouseEventSubtype: u32 = 7;
pub const kCGKeyboardEventAutorepeat: u32 = 8;
pub const kCGKeyboardEventKeycode: u32 = 9;
pub const kCGScrollWheelEventIsContinuous: u32 = 88;
pub const kCGScrollWheelEventFixedPtDeltaAxis1: u32 = 93;
pub const kCGScrollWheelEventFixedPtDeltaAxis2: u32 = 94;
pub const kCGScrollWheelEventPointDeltaAxis1: u32 = 96;
pub const kCGScrollWheelEventPointDeltaAxis2: u32 = 97;
pub const kCGScrollWheelEventScrollPhase: u32 = 99;

// CGEventField — Tablet Point & Proximity (`15..=38`, verified from `CGEventTypes.h`)
pub const kCGTabletEventPointX: u32 = 15;
pub const kCGTabletEventPointY: u32 = 16;
pub const kCGTabletEventPointZ: u32 = 17;
pub const kCGTabletEventPointButtons: u32 = 18;
pub const kCGTabletEventPointPressure: u32 = 19;
pub const kCGTabletEventTiltX: u32 = 20;
pub const kCGTabletEventTiltY: u32 = 21;
pub const kCGTabletEventRotation: u32 = 22;
pub const kCGTabletEventTangentialPressure: u32 = 23;
pub const kCGTabletEventDeviceID: u32 = 24;
pub const kCGTabletEventVendor1: u32 = 25;
pub const kCGTabletEventVendor2: u32 = 26;
pub const kCGTabletEventVendor3: u32 = 27;
pub const kCGTabletProximityEventVendorID: u32 = 28;
pub const kCGTabletProximityEventTabletID: u32 = 29;
pub const kCGTabletProximityEventPointerID: u32 = 30;
pub const kCGTabletProximityEventDeviceID: u32 = 31;
pub const kCGTabletProximityEventSystemTabletID: u32 = 32;
pub const kCGTabletProximityEventVendorPointerType: u32 = 33;
pub const kCGTabletProximityEventVendorPointerSerialNumber: u32 = 34;
pub const kCGTabletProximityEventVendorUniqueID: u32 = 35;
pub const kCGTabletProximityEventCapabilityMask: u32 = 36;
pub const kCGTabletProximityEventPointerType: u32 = 37;
pub const kCGTabletProximityEventEnterProximity: u32 = 38;

// IOLLEvent.h — Tablet capability bits & pointer types
pub const NX_TABLET_CAPABILITY_DEVICEIDMASK: i64 = 0x0001;
pub const NX_TABLET_CAPABILITY_ABSXMASK: i64 = 0x0002;
pub const NX_TABLET_CAPABILITY_ABSYMASK: i64 = 0x0004;
pub const NX_TABLET_CAPABILITY_VENDOR1MASK: i64 = 0x0008;
pub const NX_TABLET_CAPABILITY_VENDOR2MASK: i64 = 0x0010;
pub const NX_TABLET_CAPABILITY_VENDOR3MASK: i64 = 0x0020;
pub const NX_TABLET_CAPABILITY_BUTTONSMASK: i64 = 0x0040;
pub const NX_TABLET_CAPABILITY_TILTXMASK: i64 = 0x0080;
pub const NX_TABLET_CAPABILITY_TILTYMASK: i64 = 0x0100;
pub const NX_TABLET_CAPABILITY_ABSZMASK: i64 = 0x0200;
pub const NX_TABLET_CAPABILITY_PRESSUREMASK: i64 = 0x0400;
pub const NX_TABLET_CAPABILITY_TANGENTIALPRESSUREMASK: i64 = 0x0800;
pub const NX_TABLET_CAPABILITY_ORIENTINFOMASK: i64 = 0x1000;
pub const NX_TABLET_CAPABILITY_ROTATIONMASK: i64 = 0x2000;

/// Combined capability mask advertised for Apple Pencil Pro (`0x27C7`):
/// DeviceID | AbsX | AbsY | Buttons | TiltX | TiltY | AbsZ | Pressure | Rotation.
pub const SKIFF_TABLET_CAPABILITY_MASK: i64 = NX_TABLET_CAPABILITY_DEVICEIDMASK
    | NX_TABLET_CAPABILITY_ABSXMASK
    | NX_TABLET_CAPABILITY_ABSYMASK
    | NX_TABLET_CAPABILITY_BUTTONSMASK
    | NX_TABLET_CAPABILITY_TILTXMASK
    | NX_TABLET_CAPABILITY_TILTYMASK
    | NX_TABLET_CAPABILITY_ABSZMASK
    | NX_TABLET_CAPABILITY_PRESSUREMASK
    | NX_TABLET_CAPABILITY_ROTATIONMASK;

pub const NX_TABLET_POINTER_UNKNOWN: i64 = 0;
pub const NX_TABLET_POINTER_PEN: i64 = 1;
pub const NX_TABLET_POINTER_CURSOR: i64 = 2;
pub const NX_TABLET_POINTER_ERASER: i64 = 3;

// CGEventFlags / IOLLEvent.h modifier & device masks
pub const kCGEventFlagMaskAlphaShift: u64 = 0x0001_0000;
pub const kCGEventFlagMaskShift: u64 = 0x0002_0000;
pub const kCGEventFlagMaskControl: u64 = 0x0004_0000;
pub const kCGEventFlagMaskAlternate: u64 = 0x0008_0000;
pub const kCGEventFlagMaskCommand: u64 = 0x0010_0000;
pub const kCGEventFlagMaskNumericPad: u64 = 0x0020_0000;
pub const kCGEventFlagMaskHelp: u64 = 0x0040_0000;
pub const kCGEventFlagMaskSecondaryFn: u64 = 0x0080_0000;
pub const kCGEventFlagMaskNonCoalesced: u64 = 0x0000_0100;

pub const NX_DEVICELCTLKEYMASK: u64 = 0x0000_0001;
pub const NX_DEVICELSHIFTKEYMASK: u64 = 0x0000_0002;
pub const NX_DEVICERSHIFTKEYMASK: u64 = 0x0000_0004;
pub const NX_DEVICELCMDKEYMASK: u64 = 0x0000_0008;
pub const NX_DEVICERCMDKEYMASK: u64 = 0x0000_0010;
pub const NX_DEVICELALTKEYMASK: u64 = 0x0000_0020;
pub const NX_DEVICERALTKEYMASK: u64 = 0x0000_0040;
pub const NX_DEVICERCTLKEYMASK: u64 = 0x0000_2000;

// CGImage / CGBitmapContext / CGDisplayConfiguration constants
pub const kCGImageAlphaPremultipliedFirst: u32 = 2;
pub const kCGImageAlphaNoneSkipFirst: u32 = 6;
pub const kCGBitmapByteOrder32Little: u32 = 2 << 12;
pub const kCGConfigureForAppOnly: u32 = 0;

// CoreVideo constants
pub const kCVPixelFormatType_32BGRA: u32 = u32::from_be_bytes(*b"BGRA");
pub const kCVPixelBufferLock_ReadOnly: u64 = 1;

// ScreenCaptureKit enum values (`SCStream.h`)
pub const SCStreamOutputTypeScreen: isize = 0;
pub const SCFrameStatusComplete: i64 = 0;
pub const SCFrameStatusIdle: i64 = 1;
pub const SCFrameStatusBlank: i64 = 2;
pub const SCFrameStatusSuspended: i64 = 3;
pub const SCFrameStatusStarted: i64 = 4;
pub const SCFrameStatusStopped: i64 = 5;

// AppKit NSBitmapImageFileType
pub const NSBitmapImageFileTypePNG: usize = 4;

// macOS virtual key codes for TextDelete
pub const kVK_Delete: u16 = 0x33; // 51 (Backspace)
pub const kVK_ForwardDelete: u16 = 0x75; // 117 (Forward Delete)

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    pub fn CGMainDisplayID() -> CGDirectDisplayID;
    pub fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    pub fn CGDisplayCopyDisplayMode(display: CGDirectDisplayID) -> CGDisplayModeRef;
    pub fn CGDisplayCopyAllDisplayModes(
        display: CGDirectDisplayID,
        options: CFDictionaryRef,
    ) -> CFArrayRef;
    pub fn CGDisplayModeGetWidth(mode: CGDisplayModeRef) -> usize;
    pub fn CGDisplayModeGetHeight(mode: CGDisplayModeRef) -> usize;
    pub fn CGDisplayModeGetPixelWidth(mode: CGDisplayModeRef) -> usize;
    pub fn CGDisplayModeGetPixelHeight(mode: CGDisplayModeRef) -> usize;
    pub fn CGDisplayModeGetRefreshRate(mode: CGDisplayModeRef) -> f64;
    pub fn CGDisplayModeIsUsableForDesktopGUI(mode: CGDisplayModeRef) -> bool;
    pub fn CGDisplayModeGetIODisplayModeID(mode: CGDisplayModeRef) -> i32;
    pub fn CGDisplayModeRelease(mode: CGDisplayModeRef);
    pub fn CGBeginDisplayConfiguration(config: *mut CGDisplayConfigRef) -> i32;
    pub fn CGConfigureDisplayWithDisplayMode(
        config: CGDisplayConfigRef,
        display: CGDirectDisplayID,
        mode: CGDisplayModeRef,
        options: CFDictionaryRef,
    ) -> i32;
    pub fn CGCompleteDisplayConfiguration(config: CGDisplayConfigRef, option: u32) -> i32;
    pub fn CGCancelDisplayConfiguration(config: CGDisplayConfigRef) -> i32;
    pub fn CGDisplayCreateImage(display: CGDirectDisplayID) -> CGImageRef;

    pub fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut CGRect)
        -> bool;

    pub fn CGPreflightScreenCaptureAccess() -> bool;
    pub fn CGRequestScreenCaptureAccess() -> bool;

    pub fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    pub fn CGColorSpaceCreateWithName(name: CFStringRef) -> CGColorSpaceRef;
    pub fn CGColorSpaceRelease(space: CGColorSpaceRef);
    pub fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;
    pub fn CGContextDrawImage(c: CGContextRef, rect: CGRect, image: CGImageRef);
    pub fn CGContextRelease(c: CGContextRef);
    pub fn CGImageRelease(image: CGImageRef);

    pub fn CGEventSourceCreate(state_id: i32) -> CGEventSourceRef;
    pub fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
    pub fn CGEventCreateMouseEvent(
        source: CGEventSourceRef,
        mouse_type: u32,
        mouse_cursor_position: CGPoint,
        mouse_button: u32,
    ) -> CGEventRef;
    pub fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: u16,
        key_down: bool,
    ) -> CGEventRef;
    pub fn CGEventCreateScrollWheelEvent2(
        source: CGEventSourceRef,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> CGEventRef;
    pub fn CGEventSetType(event: CGEventRef, ty: u32);
    pub fn CGEventSetLocation(event: CGEventRef, location: CGPoint);
    pub fn CGEventSetFlags(event: CGEventRef, flags: u64);
    pub fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    pub fn CGEventSetDoubleValueField(event: CGEventRef, field: u32, value: f64);
    pub fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const u16,
    );
    pub fn CGEventPost(tap: u32, event: CGEventRef);

    pub static kCGDisplayShowDuplicateLowResolutionModes: CFStringRef;
    pub static kCGColorSpaceSRGB: CFStringRef;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub fn AXIsProcessTrusted() -> Boolean;
    pub fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> Boolean;
    pub static kAXTrustedCheckOptionPrompt: CFStringRef;
}

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    pub fn CVPixelBufferRetain(pixel_buffer: CVPixelBufferRef) -> CVPixelBufferRef;
    pub fn CVPixelBufferRelease(pixel_buffer: CVPixelBufferRef);
    pub fn CVPixelBufferLockBaseAddress(
        pixel_buffer: CVPixelBufferRef,
        lock_flags: u64,
    ) -> CVReturn;
    pub fn CVPixelBufferUnlockBaseAddress(
        pixel_buffer: CVPixelBufferRef,
        unlock_flags: u64,
    ) -> CVReturn;
    pub fn CVPixelBufferGetBaseAddress(pixel_buffer: CVPixelBufferRef) -> *const c_void;
    pub fn CVPixelBufferGetBytesPerRow(pixel_buffer: CVPixelBufferRef) -> usize;
    pub fn CVPixelBufferGetWidth(pixel_buffer: CVPixelBufferRef) -> usize;
    pub fn CVPixelBufferGetHeight(pixel_buffer: CVPixelBufferRef) -> usize;
}

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    pub fn CMSampleBufferIsValid(sbuf: CMSampleBufferRef) -> Boolean;
    pub fn CMSampleBufferGetImageBuffer(sbuf: CMSampleBufferRef) -> CVPixelBufferRef;
    pub fn CMSampleBufferGetSampleAttachmentsArray(
        sbuf: CMSampleBufferRef,
        create_if_necessary: Boolean,
    ) -> CFArrayRef;
}

#[link(name = "ScreenCaptureKit", kind = "framework")]
extern "C" {
    pub static SCStreamFrameInfoStatus: CFStringRef;
    pub static SCStreamFrameInfoDirtyRects: CFStringRef;
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    pub static NSPasteboardTypeString: Id;
    pub static NSPasteboardTypePNG: Id;
    pub static NSPasteboardTypeTIFF: Id;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {}

#[link(name = "objc")]
extern "C" {
    pub fn objc_getClass(name: *const c_char) -> Class;
    pub fn objc_getProtocol(name: *const c_char) -> Protocol;
    pub fn objc_allocateClassPair(
        superclass: Class,
        name: *const c_char,
        extra_bytes: usize,
    ) -> Class;
    pub fn objc_registerClassPair(cls: Class);
    pub fn class_addMethod(cls: Class, name: Sel, imp: *const c_void, types: *const c_char)
        -> bool;
    pub fn class_addIvar(
        cls: Class,
        name: *const c_char,
        size: usize,
        alignment: u8,
        types: *const c_char,
    ) -> bool;
    pub fn class_addProtocol(cls: Class, protocol: Protocol) -> bool;
    pub fn class_getInstanceVariable(cls: Class, name: *const c_char) -> Ivar;
    pub fn ivar_getOffset(v: Ivar) -> isize;
    pub fn object_getClass(obj: Id) -> Class;
    pub fn sel_registerName(name: *const c_char) -> Sel;
    pub fn objc_msgSend();
    pub fn objc_msgSendSuper();
    pub fn objc_autoreleasePoolPush() -> *mut c_void;
    pub fn objc_autoreleasePoolPop(pool: *mut c_void);
}

#[link(name = "System")]
extern "C" {
    pub fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> DispatchQueueRef;
    pub fn dispatch_release(object: *mut c_void);
    pub fn mach_absolute_time() -> u64;
    pub static _NSConcreteStackBlock: c_void;
    pub fn _Block_copy(a_block: *const c_void) -> *mut c_void;
    pub fn _Block_release(a_block: *const c_void);
}

// ---------------------------------------------------------------------------
// Safe RAII wrappers for AutoreleasePool, CoreFoundation refs, and ObjC helpers

/// Scoped Objective-C autorelease pool for non-main worker and callback threads.
pub struct AutoreleasePool(*mut c_void);

impl AutoreleasePool {
    #[inline]
    pub fn new() -> Self {
        // SAFETY: pushes a balanced Objective-C autorelease pool frame on the current thread.
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}

impl Default for AutoreleasePool {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AutoreleasePool {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: pops the autorelease pool frame created in `AutoreleasePool::new`.
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

/// Owned `CFTypeRef` released via `CFRelease` on drop.
pub struct CfOwned(CFTypeRef);

impl CfOwned {
    /// Wraps a newly created (+1 retained) CoreFoundation reference; returns `None` if null.
    #[inline]
    pub fn from_create(raw: CFTypeRef) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }

    #[inline]
    pub fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfOwned {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `self.0` is non-null and owned with +1 retain count.
        unsafe { CFRelease(self.0) };
    }
}

/// Creates a +1 owned `CFStringRef` from a UTF-8 Rust `&str`.
pub fn cf_str(s: &str) -> Option<CfOwned> {
    // SAFETY: `s` is valid UTF-8 for `s.len()` bytes.
    let raw = unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            s.as_ptr(),
            s.len() as isize,
            kCFStringEncodingUTF8,
            0,
        )
    };
    CfOwned::from_create(raw)
}

/// Creates a +1 owned `CFNumberRef` holding a 32-bit signed integer.
pub fn cf_number_i32(val: i32) -> Option<CfOwned> {
    // SAFETY: `val` lives for the duration of `CFNumberCreate`.
    let raw = unsafe {
        CFNumberCreate(
            std::ptr::null(),
            kCFNumberSInt32Type,
            (&val as *const i32).cast(),
        )
    };
    CfOwned::from_create(raw)
}

/// Creates a +1 owned `CFDataRef` copying `bytes`.
pub fn cf_data(bytes: &[u8]) -> Option<CfOwned> {
    // SAFETY: `bytes` is valid for `bytes.len()` bytes.
    let raw = unsafe { CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize) };
    CfOwned::from_create(raw)
}

/// Reads a `CFStringRef` (or toll-free bridged `NSString *`) into a Rust `String`.
///
/// # Safety
/// `s` must be null or a valid `CFStringRef` / `NSString *`.
pub unsafe fn cf_string_to_rust(s: CFStringRef) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let utf16_len = CFStringGetLength(s);
    if utf16_len == 0 {
        return Some(String::new());
    }
    let max_bytes = CFStringGetMaximumSizeForEncoding(utf16_len, kCFStringEncodingUTF8) + 1;
    let mut buf = vec![0u8; max_bytes.max(64) as usize];
    if CFStringGetCString(
        s,
        buf.as_mut_ptr().cast::<c_char>(),
        buf.len() as isize,
        kCFStringEncodingUTF8,
    ) != 0
    {
        let cstr = CStr::from_ptr(buf.as_ptr().cast::<c_char>());
        return Some(cstr.to_string_lossy().into_owned());
    }
    None
}

/// Extracts an `i64` from a `CFDictionaryRef` entry storing a `CFNumberRef`.
///
/// # Safety
/// `dict` must be a valid `CFDictionaryRef` and `key` a valid key pointer.
pub unsafe fn cf_dict_i64(dict: CFDictionaryRef, key: *const c_void) -> Option<i64> {
    if dict.is_null() || key.is_null() {
        return None;
    }
    let val = CFDictionaryGetValue(dict, key);
    if val.is_null() {
        return None;
    }
    let mut out = 0i64;
    (CFNumberGetValue(val, kCFNumberSInt64Type, (&mut out as *mut i64).cast()) != 0).then_some(out)
}

/// Copies the native failure before the autorelease pool drains.
///
/// # Safety
/// The argument must be null or a valid NSError for the duration of this call.
pub unsafe fn screen_capture_error(err: Id) -> Option<super::ScreenCaptureError> {
    if err.is_null() {
        return None;
    }
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    type MsgInteger = unsafe extern "C" fn(Id, Sel) -> isize;
    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    let send_integer: MsgInteger = std::mem::transmute(objc_msgSend as *const ());
    let desc = send_id(err, sel_registerName(c"localizedDescription".as_ptr()));
    let domain = send_id(err, sel_registerName(c"domain".as_ptr()));
    Some(super::ScreenCaptureError {
        domain: cf_string_to_rust(domain.cast()),
        code: send_integer(err, sel_registerName(c"code".as_ptr())),
        description: cf_string_to_rust(desc.cast()).unwrap_or_else(|| "NSError".into()),
    })
}

/// Retains an Objective-C object (`[obj retain]`).
///
/// # Safety
/// `obj` must be null or a valid Objective-C object.
pub unsafe fn objc_retain(obj: Id) -> Id {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    send_id(obj, sel_registerName(c"retain".as_ptr()))
}

/// Releases an Objective-C object (`[obj release]`).
///
/// # Safety
/// `obj` must be null or a valid Objective-C object with +1 ownership.
pub unsafe fn objc_release(obj: Id) {
    if obj.is_null() {
        return;
    }
    type MsgVoid = unsafe extern "C" fn(Id, Sel);
    let send_void: MsgVoid = std::mem::transmute(objc_msgSend as *const ());
    send_void(obj, sel_registerName(c"release".as_ptr()));
}

/// Checks whether the process currently holds macOS Screen Recording permission.
pub fn preflight_screen_capture_access() -> bool {
    // SAFETY: stateless CoreGraphics permission check.
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Prompts macOS Screen Recording permission dialog if not yet granted.
pub fn request_screen_capture_access() -> bool {
    // SAFETY: CoreGraphics permission request API.
    unsafe { CGRequestScreenCaptureAccess() }
}

/// Checks whether the process currently holds macOS Accessibility permission.
pub fn is_accessibility_trusted() -> bool {
    // SAFETY: stateless ApplicationServices trust query.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Prompts the macOS Accessibility trust dialog once if not trusted.
pub fn prompt_accessibility_trust() -> bool {
    // SAFETY: creates a temporary 1-entry CFDictionary with kAXTrustedCheckOptionPrompt=true.
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt as CFTypeRef];
        let vals = [kCFBooleanTrue];
        let opts = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        let trusted = AXIsProcessTrustedWithOptions(opts) != 0;
        if !opts.is_null() {
            CFRelease(opts);
        }
        trusted
    }
}

// ---------------------------------------------------------------------------
// Clang Objective-C Block ABI (zero external crate dependencies)
//
// Supports synchronous and asynchronous (Block_copy'd) one-shot completion
// handlers safely across threads with zero memory leaks or UAFs.

const BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25;

#[repr(C)]
struct BlockDescriptor {
    reserved: usize,
    size: usize,
    copy_helper: unsafe extern "C" fn(dst: *mut c_void, src: *const c_void),
    dispose_helper: unsafe extern "C" fn(src: *mut c_void),
}

// SAFETY: `BlockDescriptor` contains only immutable function pointers and sizes.
unsafe impl Sync for BlockDescriptor {}

#[repr(C)]
struct RawBlock<P> {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: *const c_void,
    descriptor: *const BlockDescriptor,
    payload: *const Mutex<Option<P>>,
}

unsafe extern "C" fn block_copy_helper<P>(dst: *mut c_void, _src: *const c_void) {
    let dst = &*(dst as *const RawBlock<P>);
    if !dst.payload.is_null() {
        Arc::increment_strong_count(dst.payload);
    }
}

unsafe extern "C" fn block_dispose_helper<P>(src: *mut c_void) {
    let src = &*(src as *const RawBlock<P>);
    if !src.payload.is_null() {
        Arc::decrement_strong_count(src.payload);
    }
}

/// Calls `invoke_api` with a stack-allocated Objective-C block matching signature
/// `void (^)(Id)` (e.g. `startCaptureWithCompletionHandler:`, `stopCaptureWithCompletionHandler:`).
///
/// The closure `handler` runs at most once, whether Objective-C invokes the block
/// synchronously or copies it via `_Block_copy` for asynchronous delivery.
///
/// # Safety
/// The callee passed the block pointer must treat it as an Objective-C block of signature
/// `void (^)(Id)` (and copy it via `_Block_copy` if retaining past the call).
pub unsafe fn with_block_1<F, R>(handler: F, invoke_api: impl FnOnce(*const c_void) -> R) -> R
where
    F: FnOnce(Id) + Send + 'static,
{
    unsafe extern "C" fn trampoline<F: FnOnce(Id) + Send + 'static>(
        block: *mut RawBlock<F>,
        arg0: Id,
    ) {
        let _pool = AutoreleasePool::new();
        let state = &*(*block).payload;
        if let Some(f) = state.lock().take() {
            f(arg0);
        }
    }

    let payload_arc = Arc::new(Mutex::new(Some(handler)));
    let payload_raw = Arc::into_raw(payload_arc);

    struct StackRelease<P>(*const Mutex<Option<P>>);
    impl<P> Drop for StackRelease<P> {
        fn drop(&mut self) {
            // SAFETY: balances the initial `Arc::into_raw`; any `_Block_copy` added its own ref.
            unsafe { drop(Arc::from_raw(self.0)) };
        }
    }
    let _guard = StackRelease(payload_raw);

    invoke_api_static(payload_raw, trampoline::<F> as *const c_void, invoke_api)
}

/// Helper keeping `BlockDescriptor` in static read-only data (safe even when Objective-C
/// retains a heap copy of the block past the caller's stack frame).
unsafe fn invoke_api_static<F, R>(
    payload_raw: *const Mutex<Option<F>>,
    invoke: *const c_void,
    invoke_api: impl FnOnce(*const c_void) -> R,
) -> R {
    trait HasDesc {
        const DESC: BlockDescriptor;
    }
    impl<T> HasDesc for T {
        const DESC: BlockDescriptor = BlockDescriptor {
            reserved: 0,
            size: std::mem::size_of::<RawBlock<T>>(),
            copy_helper: block_copy_helper::<T>,
            dispose_helper: block_dispose_helper::<T>,
        };
    }
    let block = RawBlock::<F> {
        isa: std::ptr::addr_of!(_NSConcreteStackBlock).cast(),
        flags: BLOCK_HAS_COPY_DISPOSE,
        reserved: 0,
        invoke,
        descriptor: &<F as HasDesc>::DESC,
        payload: payload_raw,
    };
    invoke_api((&block as *const RawBlock<F>).cast())
}

/// Calls `invoke_api` with a stack-allocated Objective-C block matching signature
/// `void (^)(Id, Id)` (e.g. `SCShareableContent::getShareableContentWithCompletionHandler:`).
///
/// # Safety
/// The callee passed the block pointer must treat it as an Objective-C block of signature
/// `void (^)(Id, Id)` (and copy it via `_Block_copy` if retaining past the call).
pub unsafe fn with_block_2<F, R>(handler: F, invoke_api: impl FnOnce(*const c_void) -> R) -> R
where
    F: FnOnce(Id, Id) + Send + 'static,
{
    unsafe extern "C" fn trampoline<F: FnOnce(Id, Id) + Send + 'static>(
        block: *mut RawBlock<F>,
        arg0: Id,
        arg1: Id,
    ) {
        let _pool = AutoreleasePool::new();
        let state = &*(*block).payload;
        if let Some(f) = state.lock().take() {
            f(arg0, arg1);
        }
    }

    let payload_arc = Arc::new(Mutex::new(Some(handler)));
    let payload_raw = Arc::into_raw(payload_arc);

    struct StackRelease<P>(*const Mutex<Option<P>>);
    impl<P> Drop for StackRelease<P> {
        fn drop(&mut self) {
            // SAFETY: balances the initial `Arc::into_raw`.
            unsafe { drop(Arc::from_raw(self.0)) };
        }
    }
    let _guard = StackRelease(payload_raw);

    invoke_api_static(payload_raw, trampoline::<F> as *const c_void, invoke_api)
}
