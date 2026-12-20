//! Push-based macOS screen capture over `ScreenCaptureKit` (`SCStream`), implementing
//! [`crate::backend::Capture`] and [`crate::backend::CaptureFactory`].
//!
//! Captures the main display at up to 120 fps in `kCVPixelFormatType_32BGRA` (sRGB) with
//! `showsCursor = false` (cursor images stream separately via `Down::Cursor`). Frame
//! delivery pushes directly into a single-slot retained `CVPixelBufferRef` mailbox (zero
//! leaks when unconsumed frames are replaced) and wakes [`crate::seat::Desk`] via
//! `desk.wake()`, so `Capture::event_source()` returns `EventSource::Push`.

use super::ffi::*;
use super::DisplayGeometry;
use super::QuartzError;
use crate::backend::BackendError;
use crate::backend::{Capture, CaptureFactory, EventSource};
use crate::convert::{Rows, I420};
use crate::seat::Desk;
use crate::video::{ActiveMap, Band, Damage, Pending};
use parking_lot::{Condvar, Mutex};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

const CAPTURE_FPS_ACTIVE: i32 = 120;
const CAPTURE_FPS_IDLE: i32 = 1;
const SC_CAPTURE_RESOLUTION_BEST: isize = 1;

// ---------------------------------------------------------------------------
// RAII wrappers for CVPixelBuffer lifetime and read-only base-address lock

struct RetainedPixelBuffer(CVPixelBufferRef);

// SAFETY: `CVPixelBufferRef` is a thread-safe CoreFoundation/CoreVideo reference-counted object.
unsafe impl Send for RetainedPixelBuffer {}

impl RetainedPixelBuffer {
    /// Retains `pb` (+1 refcount) and wraps it for automatic `CVPixelBufferRelease` on drop.
    ///
    /// # Safety
    /// `pb` must be a valid non-null `CVPixelBufferRef`.
    unsafe fn retain(pb: CVPixelBufferRef) -> Self {
        CVPixelBufferRetain(pb);
        Self(pb)
    }
}

impl Drop for RetainedPixelBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: balances `CVPixelBufferRetain` in `RetainedPixelBuffer::retain`.
            unsafe { CVPixelBufferRelease(self.0) };
        }
    }
}

struct PixelBufferLock {
    pb: CVPixelBufferRef,
}

impl PixelBufferLock {
    /// Read-locks `pb`'s base address; unlocks automatically on drop.
    fn lock(pb: CVPixelBufferRef) -> Result<Self, QuartzError> {
        // SAFETY: `pb` is retained by the caller for longer than this lock guard.
        let ret = unsafe { CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly) };
        if ret != 0 {
            return Err(QuartzError::Lock(ret));
        }
        Ok(Self { pb })
    }

    fn as_slice(&self, expected_w: u32, expected_h: u32) -> Result<(&[u8], usize), QuartzError> {
        // SAFETY: pixel buffer is locked read-only for the lifetime of `&self`.
        unsafe {
            let base = CVPixelBufferGetBaseAddress(self.pb) as *const u8;
            if base.is_null() {
                return Err(QuartzError::NoBaseAddress);
            }
            let stride = CVPixelBufferGetBytesPerRow(self.pb);
            let w = CVPixelBufferGetWidth(self.pb);
            let h = CVPixelBufferGetHeight(self.pb);
            let min_row = (expected_w as usize) * 4;
            if w < expected_w as usize || h < expected_h as usize || stride < min_row {
                return Err(QuartzError::Geometry {
                    w,
                    h,
                    stride,
                    expected_w,
                    expected_h,
                });
            }
            let total_bytes = stride
                .checked_mul(expected_h as usize)
                .ok_or(QuartzError::BufferOverflow)?;
            Ok((std::slice::from_raw_parts(base, total_bytes), stride))
        }
    }
}

impl Drop for PixelBufferLock {
    fn drop(&mut self) {
        // SAFETY: balances `CVPixelBufferLockBaseAddress` in `PixelBufferLock::lock`.
        unsafe {
            CVPixelBufferUnlockBaseAddress(self.pb, kCVPixelBufferLock_ReadOnly);
        }
    }
}

// ---------------------------------------------------------------------------
// Shared callback state between ScreenCaptureKit queue and capture thread

#[derive(Default)]
struct Incoming {
    latest: Option<RetainedPixelBuffer>,
    rects: Vec<(u32, u32, u32, u32)>,
    first_at: Option<Instant>,
    has_ever_received: bool,
    missed_while_paused: bool,
}

struct CallbackState {
    width: u32,
    height: u32,
    desk: Arc<Desk>,
    active: AtomicBool,
    rebuild: AtomicBool,
    incoming: Mutex<Incoming>,
    first_frame_cv: Condvar,
}

// ---------------------------------------------------------------------------
// Runtime-registered Objective-C `SCStreamOutput` + `SCStreamDelegate` class

struct DelegateClassInfo {
    cls: usize,
    ctx_offset: isize,
}

static DELEGATE_CLASS: OnceLock<DelegateClassInfo> = OnceLock::new();

fn delegate_class() -> &'static DelegateClassInfo {
    DELEGATE_CLASS.get_or_init(|| {
        // SAFETY: registers `SkiffSCStreamOutput : NSObject <SCStreamOutput, SCStreamDelegate>` once.
        unsafe {
            let superclass = objc_getClass(c"NSObject".as_ptr());
            assert!(!superclass.is_null(), "Objective-C NSObject class missing");
            let cls = objc_allocateClassPair(superclass, c"SkiffSCStreamOutput".as_ptr(), 0);
            assert!(
                !cls.is_null(),
                "objc_allocateClassPair(SkiffSCStreamOutput) failed"
            );

            let ptr_size = std::mem::size_of::<*const CallbackState>();
            let ptr_align = std::mem::align_of::<*const CallbackState>().trailing_zeros() as u8;
            let added_ivar =
                class_addIvar(cls, c"_ctx".as_ptr(), ptr_size, ptr_align, c"^v".as_ptr());
            assert!(added_ivar, "class_addIvar(_ctx) failed");

            for proto_name in [c"SCStreamOutput", c"SCStreamDelegate"] {
                let proto = objc_getProtocol(proto_name.as_ptr());
                if !proto.is_null() {
                    class_addProtocol(cls, proto);
                }
            }

            class_addMethod(
                cls,
                sel_registerName(c"stream:didOutputSampleBuffer:ofType:".as_ptr()),
                sc_did_output_sample_buffer as *const c_void,
                c"v@:@^vq".as_ptr(),
            );
            class_addMethod(
                cls,
                sel_registerName(c"stream:didStopWithError:".as_ptr()),
                sc_did_stop_with_error as *const c_void,
                c"v@:@@".as_ptr(),
            );
            class_addMethod(
                cls,
                sel_registerName(c"dealloc".as_ptr()),
                sc_delegate_dealloc as *const c_void,
                c"v@:".as_ptr(),
            );

            objc_registerClassPair(cls);
            let ivar = class_getInstanceVariable(cls, c"_ctx".as_ptr());
            assert!(!ivar.is_null(), "_ctx ivar missing after registration");
            let ctx_offset = ivar_getOffset(ivar);
            DelegateClassInfo {
                cls: cls as usize,
                ctx_offset,
            }
        }
    })
}

unsafe fn delegate_ctx_slot(this: Id) -> *mut *const CallbackState {
    let offset = delegate_class().ctx_offset;
    (this as *mut u8)
        .offset(offset)
        .cast::<*const CallbackState>()
}

unsafe extern "C" fn sc_delegate_dealloc(this: Id, _cmd: Sel) {
    let slot = delegate_ctx_slot(this);
    let raw = std::ptr::replace(slot, std::ptr::null());
    if !raw.is_null() {
        drop(Arc::from_raw(raw));
    }
    let sup = ObjcSuper {
        receiver: this,
        super_class: objc_getClass(c"NSObject".as_ptr()),
    };
    type MsgSuperVoid = unsafe extern "C" fn(*const ObjcSuper, Sel);
    let send_super: MsgSuperVoid = std::mem::transmute(objc_msgSendSuper as *const ());
    send_super(&sup, sel_registerName(c"dealloc".as_ptr()));
}

unsafe extern "C" fn sc_did_stop_with_error(this: Id, _cmd: Sel, _stream: Id, err: Id) {
    let _pool = AutoreleasePool::new();
    let raw = *delegate_ctx_slot(this);
    if raw.is_null() {
        return;
    }
    let state = &*raw;
    if let Some(error) = screen_capture_error(err) {
        log::warn!("ScreenCaptureKit stream stopped: {error}");
    }
    state.rebuild.store(true, Ordering::Release);
    state.desk.wake();
}

unsafe extern "C" fn sc_did_output_sample_buffer(
    this: Id,
    _cmd: Sel,
    _stream: Id,
    sb: CMSampleBufferRef,
    ty: isize,
) {
    let _pool = AutoreleasePool::new();
    if ty != SCStreamOutputTypeScreen || sb.is_null() || CMSampleBufferIsValid(sb) == 0 {
        return;
    }
    let raw = *delegate_ctx_slot(this);
    if raw.is_null() {
        return;
    }
    let state = &*raw;

    let att = CMSampleBufferGetSampleAttachmentsArray(sb, 0);
    let info = if !att.is_null() && CFArrayGetCount(att) > 0 {
        CFArrayGetValueAtIndex(att, 0) as CFDictionaryRef
    } else {
        std::ptr::null()
    };

    if !info.is_null() {
        if let Some(status) = cf_dict_i64(info, SCStreamFrameInfoStatus.cast()) {
            if status == SCFrameStatusStopped {
                state.rebuild.store(true, Ordering::Release);
                state.desk.wake();
                return;
            }
            if status != SCFrameStatusComplete && status != SCFrameStatusStarted {
                return;
            }
        }
    }

    let pb = CMSampleBufferGetImageBuffer(sb);
    if pb.is_null() {
        return;
    }

    let (w, h) = (state.width, state.height);
    let pb_w = CVPixelBufferGetWidth(pb);
    let pb_h = CVPixelBufferGetHeight(pb);
    if pb_w < w as usize || pb_h < h as usize {
        state.rebuild.store(true, Ordering::Release);
        state.desk.wake();
        return;
    }

    let active = state.active.load(Ordering::Acquire);
    let mut should_wake = false;
    let mut notify_first = false;
    {
        let mut inc = state.incoming.lock();
        if !active && inc.has_ever_received {
            inc.missed_while_paused = true;
            return;
        }

        let force_full = !inc.has_ever_received || inc.missed_while_paused;
        let rects = if force_full {
            vec![(0, 0, w, h)]
        } else {
            parse_dirty_rects(info, w, h)
        };

        // Replacing `inc.latest` drops any previous unconsumed `RetainedPixelBuffer`
        // (calling `CVPixelBufferRelease`) so zero pixel buffers can leak.
        inc.latest = Some(RetainedPixelBuffer::retain(pb));
        if !inc.has_ever_received {
            inc.has_ever_received = true;
            notify_first = true;
        }
        inc.missed_while_paused = false;

        if !rects.is_empty() {
            inc.rects.extend(rects);
            inc.first_at.get_or_insert_with(Instant::now);
            should_wake = active;
        }
    }

    if notify_first {
        state.first_frame_cv.notify_all();
    }
    if should_wake {
        state.desk.wake();
    }
}

/// Reads `SCStreamFrameInfoDirtyRects` from the sample buffer attachment dictionary.
///
/// Handles both `CFDictionary` rect representations (`CGRectMakeWithDictionaryRepresentation`)
/// and `NSValue` (`getValue:size:`) elements, falling back to full-frame damage when absent.
unsafe fn parse_dirty_rects(info: CFDictionaryRef, w: u32, h: u32) -> Vec<(u32, u32, u32, u32)> {
    if info.is_null() {
        return vec![(0, 0, w, h)];
    }
    let list = CFDictionaryGetValue(info, SCStreamFrameInfoDirtyRects.cast()) as CFArrayRef;
    if list.is_null() {
        return vec![(0, 0, w, h)];
    }
    let count = CFArrayGetCount(list);
    if count <= 0 {
        return Vec::new();
    }

    let dict_type_id = CFDictionaryGetTypeID();
    let ns_value_cls = objc_getClass(c"NSValue".as_ptr());
    type MsgIsKind = unsafe extern "C" fn(Id, Sel, Class) -> i8;
    type MsgGetValue = unsafe extern "C" fn(Id, Sel, *mut c_void, usize);
    let send_is_kind: MsgIsKind = std::mem::transmute(objc_msgSend as *const ());
    let send_get_value: MsgGetValue = std::mem::transmute(objc_msgSend as *const ());
    let sel_is_kind = sel_registerName(c"isKindOfClass:".as_ptr());
    let sel_get_value_size = sel_registerName(c"getValue:size:".as_ptr());

    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let elem = CFArrayGetValueAtIndex(list, i);
        if elem.is_null() {
            continue;
        }
        let mut r = CGRect::default();
        let parsed = if CFGetTypeID(elem) == dict_type_id {
            CGRectMakeWithDictionaryRepresentation(elem, &mut r)
        } else if !ns_value_cls.is_null()
            && send_is_kind(elem as Id, sel_is_kind, ns_value_cls) != 0
        {
            send_get_value(
                elem as Id,
                sel_get_value_size,
                (&mut r as *mut CGRect).cast(),
                std::mem::size_of::<CGRect>(),
            );
            true
        } else {
            false
        };
        if parsed {
            if let Some(clamped) = clamp_dirty_rect(r, w, h) {
                out.push(clamped);
            }
        }
    }
    out
}

/// Clamps a floating-point `CGRect` (in pixel coordinates) to `[0, w] x [0, h]`.
pub fn clamp_dirty_rect(r: CGRect, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    if !r.origin.x.is_finite()
        || !r.origin.y.is_finite()
        || !r.size.width.is_finite()
        || !r.size.height.is_finite()
        || r.size.width <= 0.0
        || r.size.height <= 0.0
    {
        return None;
    }
    let wf = f64::from(w);
    let hf = f64::from(h);
    let x0 = r.origin.x.floor().clamp(0.0, wf) as u32;
    let y0 = r.origin.y.floor().clamp(0.0, hf) as u32;
    let x1 = (r.origin.x + r.size.width).ceil().clamp(0.0, wf) as u32;
    let y1 = (r.origin.y + r.size.height).ceil().clamp(0.0, hf) as u32;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

// ---------------------------------------------------------------------------
// ScreenCaptureKit stream construction helpers

struct SendId(Id);
// SAFETY: ScreenCaptureKit ObjC objects (`SCDisplay`, `SCStream`, delegate) are thread-safe.
unsafe impl Send for SendId {}

/// Queries `SCShareableContent` synchronously (timeout 10s) for a retained `SCDisplay` matching `display_id`.
fn fetch_shareable_display(display_id: CGDirectDisplayID) -> Result<Id, QuartzError> {
    let _pool = AutoreleasePool::new();
    let (tx, rx) = mpsc::channel::<Result<SendId, QuartzError>>();

    // SAFETY: calls `+[SCShareableContent getShareableContentWithCompletionHandler:]`.
    unsafe {
        let cls = objc_getClass(c"SCShareableContent".as_ptr());
        if cls.is_null() {
            return Err(QuartzError::ShareableContentUnavailable);
        }
        type MsgBlock = unsafe extern "C" fn(Class, Sel, *const c_void);
        let send_block: MsgBlock = std::mem::transmute(objc_msgSend as *const ());

        with_block_2(
            move |content: Id, err: Id| {
                let res = if !content.is_null() {
                    find_sc_display(content, display_id).map(SendId)
                } else {
                    Err(QuartzError::ShareableContent(screen_capture_error(err)))
                };
                let _ = tx.send(res);
            },
            |block| {
                send_block(
                    cls,
                    sel_registerName(c"getShareableContentWithCompletionHandler:".as_ptr()),
                    block,
                );
            },
        );
    }

    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(SendId(disp))) => Ok(disp),
        Ok(Err(e)) => Err(e),
        Err(source) => Err(QuartzError::QueryTimeout(source)),
    }
}

unsafe fn find_sc_display(content: Id, display_id: CGDirectDisplayID) -> Result<Id, QuartzError> {
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    type MsgUsize = unsafe extern "C" fn(Id, Sel) -> usize;
    type MsgAt = unsafe extern "C" fn(Id, Sel, usize) -> Id;
    type MsgU32 = unsafe extern "C" fn(Id, Sel) -> u32;

    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    let send_usize: MsgUsize = std::mem::transmute(objc_msgSend as *const ());
    let send_at: MsgAt = std::mem::transmute(objc_msgSend as *const ());
    let send_u32: MsgU32 = std::mem::transmute(objc_msgSend as *const ());

    let displays = send_id(content, sel_registerName(c"displays".as_ptr()));
    if displays.is_null() {
        return Err(QuartzError::NoDisplays);
    }
    let count = send_usize(displays, sel_registerName(c"count".as_ptr()));
    let sel_at = sel_registerName(c"objectAtIndex:".as_ptr());
    let sel_disp_id = sel_registerName(c"displayID".as_ptr());
    for i in 0..count {
        let d = send_at(displays, sel_at, i);
        if !d.is_null() && send_u32(d, sel_disp_id) == display_id {
            return Ok(objc_retain(d));
        }
    }
    Err(QuartzError::DisplayMissing(display_id))
}

/// Builds a +1 owned `SCStreamConfiguration` for `(width, height)` at `fps` in 32BGRA sRGB.
unsafe fn build_sc_config(width: u32, height: u32, fps: i32) -> Result<Id, QuartzError> {
    let cls = objc_getClass(c"SCStreamConfiguration".as_ptr());
    if cls.is_null() {
        return Err(QuartzError::ConfigurationUnavailable);
    }
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    type MsgUsize = unsafe extern "C" fn(Id, Sel, usize);
    type MsgTime = unsafe extern "C" fn(Id, Sel, CMTime);
    type MsgU32 = unsafe extern "C" fn(Id, Sel, u32);
    type MsgBool = unsafe extern "C" fn(Id, Sel, i8);
    type MsgIsize = unsafe extern "C" fn(Id, Sel, isize);
    type MsgPtr = unsafe extern "C" fn(Id, Sel, CFStringRef);
    type MsgResponds = unsafe extern "C" fn(Id, Sel, Sel) -> i8;

    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    let send_usize: MsgUsize = std::mem::transmute(objc_msgSend as *const ());
    let send_time: MsgTime = std::mem::transmute(objc_msgSend as *const ());
    let send_u32: MsgU32 = std::mem::transmute(objc_msgSend as *const ());
    let send_bool: MsgBool = std::mem::transmute(objc_msgSend as *const ());
    let send_isize: MsgIsize = std::mem::transmute(objc_msgSend as *const ());
    let send_ptr: MsgPtr = std::mem::transmute(objc_msgSend as *const ());
    let send_responds: MsgResponds = std::mem::transmute(objc_msgSend as *const ());

    let raw = send_id(cls, sel_registerName(c"alloc".as_ptr()));
    let cfg = send_id(raw, sel_registerName(c"init".as_ptr()));
    if cfg.is_null() {
        return Err(QuartzError::Configuration);
    }

    send_usize(cfg, sel_registerName(c"setWidth:".as_ptr()), width as usize);
    send_usize(
        cfg,
        sel_registerName(c"setHeight:".as_ptr()),
        height as usize,
    );
    send_time(
        cfg,
        sel_registerName(c"setMinimumFrameInterval:".as_ptr()),
        CMTime::make(1, fps.max(1)),
    );
    send_u32(
        cfg,
        sel_registerName(c"setPixelFormat:".as_ptr()),
        kCVPixelFormatType_32BGRA,
    );
    send_bool(cfg, sel_registerName(c"setShowsCursor:".as_ptr()), 0);
    send_bool(cfg, sel_registerName(c"setScalesToFit:".as_ptr()), 0);
    send_isize(cfg, sel_registerName(c"setQueueDepth:".as_ptr()), 3);
    send_ptr(
        cfg,
        sel_registerName(c"setColorSpaceName:".as_ptr()),
        kCGColorSpaceSRGB,
    );

    let sel_res = sel_registerName(c"setCaptureResolution:".as_ptr());
    if send_responds(
        cfg,
        sel_registerName(c"respondsToSelector:".as_ptr()),
        sel_res,
    ) != 0
    {
        send_isize(cfg, sel_res, SC_CAPTURE_RESOLUTION_BEST);
    }

    Ok(cfg)
}

/// Fallback BGRX snapshot via `CGDisplayCreateImage` rendered into sRGB 32BGRA.
fn capture_cg_display_image(
    display: CGDirectDisplayID,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, QuartzError> {
    let (w, h) = (width as usize, height as usize);
    let mut buf = vec![0u8; w * h * 4];
    // SAFETY: draws the display's CGImage into a caller-owned BGRX bitmap context.
    unsafe {
        let img = CGDisplayCreateImage(display);
        if img.is_null() {
            return Err(QuartzError::DisplayImage);
        }
        let cs = {
            let srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            if srgb.is_null() {
                CGColorSpaceCreateDeviceRGB()
            } else {
                srgb
            }
        };
        let ctx = CGBitmapContextCreate(
            buf.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            cs,
            kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little,
        );
        CGColorSpaceRelease(cs);
        if ctx.is_null() {
            CGImageRelease(img);
            return Err(QuartzError::BitmapContext);
        }
        CGContextDrawImage(
            ctx,
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: w as f64,
                    height: h as f64,
                },
            },
            img,
        );
        CGContextRelease(ctx);
        CGImageRelease(img);
    }
    Ok(buf)
}

// ---------------------------------------------------------------------------
// `QuartzCaptureFactory` & `QuartzCapturer`

/// Factory building fresh [`QuartzCapturer`] instances on startup and after resolution changes.
pub struct QuartzCaptureFactory {
    display: CGDirectDisplayID,
    desk: Arc<Desk>,
    geometry: Arc<Mutex<DisplayGeometry>>,
}

impl QuartzCaptureFactory {
    pub fn new(
        display: CGDirectDisplayID,
        desk: Arc<Desk>,
        geometry: Arc<Mutex<DisplayGeometry>>,
    ) -> Self {
        Self {
            display,
            desk,
            geometry,
        }
    }
}

impl CaptureFactory for QuartzCaptureFactory {
    type Capturer = QuartzCapturer;

    fn build(&mut self, convert_threads: usize) -> Result<Self::Capturer, String> {
        self.build_typed(convert_threads).map_err(|e| e.to_string())
    }

    fn build_typed(&mut self, convert_threads: usize) -> Result<Self::Capturer, BackendError> {
        QuartzCapturer::new(
            self.display,
            self.desk.clone(),
            self.geometry.clone(),
            convert_threads,
        )
    }
}

/// Active push-based `ScreenCaptureKit` display capturer implementing [`Capture`].
pub struct QuartzCapturer {
    display: CGDirectDisplayID,
    width: u32,
    height: u32,
    geometry: Arc<Mutex<DisplayGeometry>>,
    initial_bounds: CGRect,
    stream: Id,
    delegate: Id,
    queue: DispatchQueueRef,
    state: Arc<CallbackState>,
    current: Option<RetainedPixelBuffer>,
    damage: Damage,
    rows: Rows,
    active: bool,
    last_bounds_check: Instant,
}

// SAFETY: `QuartzCapturer` owns its ScreenCaptureKit handles and runs on the single capture thread.
unsafe impl Send for QuartzCapturer {}

impl QuartzCapturer {
    pub fn new(
        display: CGDirectDisplayID,
        desk: Arc<Desk>,
        geometry: Arc<Mutex<DisplayGeometry>>,
        convert_threads: usize,
    ) -> Result<Self, BackendError> {
        let _pool = AutoreleasePool::new();
        let geom = DisplayGeometry::for_display(display);
        *geometry.lock() = geom;
        let (width, height) = (geom.width, geom.height);
        let rows = Rows::new(convert_threads)?;

        let sc_display = fetch_shareable_display(display)?;

        let state = Arc::new(CallbackState {
            width,
            height,
            desk,
            active: AtomicBool::new(true),
            rebuild: AtomicBool::new(false),
            incoming: Mutex::new(Incoming::default()),
            first_frame_cv: Condvar::new(),
        });

        let (stream, delegate, queue) =
            Self::start_stream(sc_display, width, height, state.clone())?;

        let mut cap = Self {
            display,
            width,
            height,
            geometry,
            initial_bounds: geom.bounds,
            stream,
            delegate,
            queue,
            state,
            current: None,
            damage: Damage::new(width, height),
            rows,
            active: true,
            last_bounds_check: Instant::now(),
        };

        // Wait briefly for the initial ScreenCaptureKit frame so `StartKey` and early
        // snapshots have a GPU-captured frame immediately ready.
        {
            let mut inc = cap.state.incoming.lock();
            if !inc.has_ever_received {
                let _ = cap
                    .state
                    .first_frame_cv
                    .wait_for(&mut inc, Duration::from_millis(500));
            }
        }
        cap.pump_typed()?;

        log::info!(
            "ScreenCaptureKit capturing display {display} at {width}x{height} @ {CAPTURE_FPS_ACTIVE} fps (32BGRA sRGB)"
        );
        Ok(cap)
    }

    fn start_stream(
        sc_display: Id,
        width: u32,
        height: u32,
        state: Arc<CallbackState>,
    ) -> Result<(Id, Id, DispatchQueueRef), QuartzError> {
        // SAFETY: constructs SCContentFilter, SCStreamConfiguration, delegate, queue, and SCStream.
        let (stream, delegate, queue) = unsafe {
            type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
            type MsgFilter = unsafe extern "C" fn(Id, Sel, Id, Id) -> Id;
            type MsgStreamInit = unsafe extern "C" fn(Id, Sel, Id, Id, Id) -> Id;
            type MsgAddOutput =
                unsafe extern "C" fn(Id, Sel, Id, isize, DispatchQueueRef, *mut Id) -> i8;
            type MsgStart = unsafe extern "C" fn(Id, Sel, *const c_void);

            let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
            let send_filter: MsgFilter = std::mem::transmute(objc_msgSend as *const ());
            let send_stream_init: MsgStreamInit = std::mem::transmute(objc_msgSend as *const ());
            let send_add_output: MsgAddOutput = std::mem::transmute(objc_msgSend as *const ());
            let send_start: MsgStart = std::mem::transmute(objc_msgSend as *const ());

            // Create delegate instance and install Arc<CallbackState> into `_ctx` ivar.
            let del_cls = delegate_class().cls as Class;
            let del_raw = send_id(del_cls, sel_registerName(c"alloc".as_ptr()));
            let delegate = send_id(del_raw, sel_registerName(c"init".as_ptr()));
            if delegate.is_null() {
                objc_release(sc_display);
                return Err(QuartzError::Delegate);
            }
            *delegate_ctx_slot(delegate) = Arc::into_raw(state);

            // Create SCContentFilter(display: sc_display, excludingWindows: @[]).
            let arr_cls = objc_getClass(c"NSArray".as_ptr());
            let empty_arr = send_id(arr_cls, sel_registerName(c"array".as_ptr()));
            let filter_cls = objc_getClass(c"SCContentFilter".as_ptr());
            let filter_raw = send_id(filter_cls, sel_registerName(c"alloc".as_ptr()));
            let filter = send_filter(
                filter_raw,
                sel_registerName(c"initWithDisplay:excludingWindows:".as_ptr()),
                sc_display,
                empty_arr,
            );
            objc_release(sc_display);
            if filter.is_null() {
                objc_release(delegate);
                return Err(QuartzError::ContentFilter);
            }

            let cfg = match build_sc_config(width, height, CAPTURE_FPS_ACTIVE) {
                Ok(c) => c,
                Err(e) => {
                    objc_release(filter);
                    objc_release(delegate);
                    return Err(e);
                }
            };

            let stream_cls = objc_getClass(c"SCStream".as_ptr());
            let stream_raw = send_id(stream_cls, sel_registerName(c"alloc".as_ptr()));
            let stream = send_stream_init(
                stream_raw,
                sel_registerName(c"initWithFilter:configuration:delegate:".as_ptr()),
                filter,
                cfg,
                delegate,
            );
            objc_release(cfg);
            objc_release(filter);
            if stream.is_null() {
                objc_release(delegate);
                return Err(QuartzError::Stream);
            }

            let queue = dispatch_queue_create(c"skiff.sck.capture".as_ptr(), std::ptr::null());
            if queue.is_null() {
                objc_release(stream);
                objc_release(delegate);
                return Err(QuartzError::DispatchQueue);
            }

            let mut add_err: Id = std::ptr::null_mut();
            let added = send_add_output(
                stream,
                sel_registerName(c"addStreamOutput:type:sampleHandlerQueue:error:".as_ptr()),
                delegate,
                SCStreamOutputTypeScreen,
                queue,
                &mut add_err,
            );
            if added == 0 {
                let error = screen_capture_error(add_err);
                objc_release(stream);
                objc_release(delegate);
                dispatch_release(queue);
                return Err(QuartzError::AddOutput(error));
            }

            let (tx, rx) = mpsc::channel::<Result<(), QuartzError>>();
            with_block_1(
                move |err: Id| {
                    let result = if err.is_null() {
                        Ok(())
                    } else {
                        Err(QuartzError::Start(screen_capture_error(err)))
                    };
                    let _ = tx.send(result);
                },
                |block| {
                    send_start(
                        stream,
                        sel_registerName(c"startCaptureWithCompletionHandler:".as_ptr()),
                        block,
                    );
                },
            );

            match rx.recv_timeout(Duration::from_secs(10)) {
                Ok(Ok(())) => (stream, delegate, queue),
                Ok(Err(e)) => {
                    objc_release(stream);
                    objc_release(delegate);
                    dispatch_release(queue);
                    return Err(e);
                }
                Err(source) => {
                    objc_release(stream);
                    objc_release(delegate);
                    dispatch_release(queue);
                    return Err(QuartzError::StartTimeout(source));
                }
            }
        };

        Ok((stream, delegate, queue))
    }

    fn adopt_latest(&mut self) {
        let mut inc = self.state.incoming.lock();
        if let Some(frame) = inc.latest.take() {
            self.current = Some(frame);
        }
        let first_at = inc.first_at.take().unwrap_or_else(Instant::now);
        for (x0, y0, x1, y1) in inc.rects.drain(..) {
            self.damage.add_rect(x0, y0, x1, y1, first_at);
        }
    }
}

impl Capture for QuartzCapturer {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Push-based ScreenCaptureKit backend: wakes `Desk` directly on frame arrival.
    fn event_source(&self) -> EventSource<'_> {
        EventSource::Push
    }

    fn pump(&mut self) -> Result<(), String> {
        self.pump_typed().map_err(|e| e.to_string())
    }

    fn pump_typed(&mut self) -> Result<(), BackendError> {
        self.adopt_latest();

        // Periodically detect external display resolution changes (e.g. System Settings).
        if self.last_bounds_check.elapsed() >= Duration::from_millis(500) {
            self.last_bounds_check = Instant::now();
            let live = DisplayGeometry::for_display(self.display);
            if live.width != self.width
                || live.height != self.height
                || live.bounds != self.initial_bounds
            {
                *self.geometry.lock() = live;
                self.state.rebuild.store(true, Ordering::Release);
            }
        }
        Ok(())
    }

    fn set_active(&mut self, active: bool) -> Result<(), String> {
        self.set_active_typed(active).map_err(|e| e.to_string())
    }

    fn set_active_typed(&mut self, active: bool) -> Result<(), BackendError> {
        if self.active == active {
            return Ok(());
        }
        self.active = active;
        self.state.active.store(active, Ordering::Release);

        if !active {
            self.damage.clear();
            let mut inc = self.state.incoming.lock();
            inc.rects.clear();
            inc.first_at = None;
        }

        // Throttle ScreenCaptureKit frame rate down to 1 Hz when unwatched and restore
        // 120 Hz immediately on watch to save GPU/WindowServer compositing power.
        let _pool = AutoreleasePool::new();
        let fps = if active {
            CAPTURE_FPS_ACTIVE
        } else {
            CAPTURE_FPS_IDLE
        };
        // SAFETY: updates SCStream configuration asynchronously with null completion handler.
        unsafe {
            if let Ok(cfg) = build_sc_config(self.width, self.height, fps) {
                type MsgUpdate = unsafe extern "C" fn(Id, Sel, Id, *const c_void);
                let send_update: MsgUpdate = std::mem::transmute(objc_msgSend as *const ());
                send_update(
                    self.stream,
                    sel_registerName(c"updateConfiguration:completionHandler:".as_ptr()),
                    cfg,
                    std::ptr::null(),
                );
                objc_release(cfg);
            }
        }
        Ok(())
    }

    fn needs_rebuild(&self) -> bool {
        self.state.rebuild.load(Ordering::Acquire)
    }

    fn pending(&self) -> Pending {
        self.damage.pending()
    }

    fn clear_damage(&mut self) {
        self.damage.clear();
    }

    fn take_damage_into(&mut self, dst: &mut ActiveMap) -> Pending {
        self.damage.take_into(dst)
    }

    fn full(&self) -> Band {
        Band {
            x0: 0,
            y0: 0,
            x1: self.width,
            y1: self.height,
        }
    }

    fn snapshot(&mut self) -> Result<Vec<u8>, String> {
        self.snapshot_typed().map_err(|e| e.to_string())
    }

    fn snapshot_typed(&mut self) -> Result<Vec<u8>, BackendError> {
        self.adopt_latest();
        if let Some(ref pb) = self.current {
            let lock = PixelBufferLock::lock(pb.0)?;
            let (slice, stride) = lock.as_slice(self.width, self.height)?;
            let row_bytes = (self.width as usize) * 4;
            let h = self.height as usize;
            let mut out = Vec::with_capacity(row_bytes * h);
            for row in slice.chunks_exact(stride).take(h) {
                out.extend_from_slice(&row[..row_bytes]);
            }
            return Ok(out);
        }
        capture_cg_display_image(self.display, self.width, self.height).map_err(BackendError::from)
    }

    fn capture_into(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), String> {
        self.capture_into_typed(dst, bands)
            .map_err(|e| e.to_string())
    }

    fn capture_into_typed(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), BackendError> {
        if bands.is_empty() {
            return Ok(());
        }
        if self.current.is_none() {
            self.adopt_latest();
        }
        if let Some(ref pb) = self.current {
            let lock = PixelBufferLock::lock(pb.0)?;
            let (slice, stride) = lock.as_slice(self.width, self.height)?;
            return self
                .rows
                .convert_bands(slice, stride, dst, bands)
                .map_err(BackendError::from);
        }
        // Fallback when no ScreenCaptureKit frame has arrived yet (static screen on startup).
        let bgrx = capture_cg_display_image(self.display, self.width, self.height)?;
        self.rows
            .convert_bands(&bgrx, (self.width as usize) * 4, dst, bands)
            .map_err(BackendError::from)
    }
}

impl Drop for QuartzCapturer {
    fn drop(&mut self) {
        let _pool = AutoreleasePool::new();
        self.state.active.store(false, Ordering::Release);
        let (tx, rx) = mpsc::channel::<()>();
        // SAFETY: stops SCStream cleanly before releasing stream, delegate, and queue.
        unsafe {
            type MsgStop = unsafe extern "C" fn(Id, Sel, *const c_void);
            let send_stop: MsgStop = std::mem::transmute(objc_msgSend as *const ());
            with_block_1(
                move |_err: Id| {
                    let _ = tx.send(());
                },
                |block| {
                    send_stop(
                        self.stream,
                        sel_registerName(c"stopCaptureWithCompletionHandler:".as_ptr()),
                        block,
                    );
                },
            );
            let _ = rx.recv_timeout(Duration::from_secs(2));
            objc_release(self.stream);
            objc_release(self.delegate);
            dispatch_release(self.queue);
        }
    }
}
