//! PipeWire ScreenCast video capture via dynamically loaded `libpipewire-0.3.so.0`.
//!
//! Dynamically loading `libpipewire-0.3.so.0` (following `client/linux/src/shell.rs`) keeps
//! `kalino-agent` buildable without `libpipewire-0.3-dev` headers and runnable on X11 systems
//! without PipeWire installed, while connecting directly to the PipeWire FD + stream node ID
//! returned by XDG Desktop Portal `ScreenCast`.

use kalino_agent_core::frame::Frame;
use kalino_agent_core::rest::Redraws;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::os::fd::IntoRawFd;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;
use zbus::zvariant::OwnedFd;

// ---------------------------------------------------------------------------
// Dynamic library loading (libpipewire-0.3.so.0)
// ---------------------------------------------------------------------------

extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *mut c_char;
}

const RTLD_NOW: c_int = 2;

// Opaque PipeWire C types
#[repr(C)]
struct PwMainLoop {
    _private: [u8; 0],
}
#[repr(C)]
struct PwLoop {
    _private: [u8; 0],
}
#[repr(C)]
struct PwContext {
    _private: [u8; 0],
}
#[repr(C)]
struct PwCore {
    _private: [u8; 0],
}
#[repr(C)]
struct PwProperties {
    _private: [u8; 0],
}
#[repr(C)]
struct PwStream {
    _private: [u8; 0],
}
#[repr(C)]
struct SpaDict {
    _private: [u8; 0],
}

// SPA 0.2 ABI structs
#[repr(C)]
struct SpaList {
    next: *mut SpaList,
    prev: *mut SpaList,
}

#[repr(C)]
struct SpaCallbacks {
    funcs: *const c_void,
    data: *mut c_void,
}

#[repr(C)]
struct SpaHook {
    link: SpaList,
    cb: SpaCallbacks,
    removed: Option<unsafe extern "C" fn(*mut SpaHook)>,
    priv_: *mut c_void,
}

impl SpaHook {
    const fn zeroed() -> Self {
        Self {
            link: SpaList { next: ptr::null_mut(), prev: ptr::null_mut() },
            cb: SpaCallbacks { funcs: ptr::null(), data: ptr::null_mut() },
            removed: None,
            priv_: ptr::null_mut(),
        }
    }
}

#[repr(C)]
struct SpaPod {
    size: u32,
    type_: u32,
}

#[repr(C)]
struct SpaChunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

#[repr(C)]
struct SpaData {
    type_: u32,
    flags: u32,
    fd: i64,
    mapoffset: u32,
    maxsize: u32,
    data: *mut c_void,
    chunk: *mut SpaChunk,
}

#[repr(C)]
struct SpaBuffer {
    n_metas: u32,
    n_datas: u32,
    metas: *mut c_void,
    datas: *mut SpaData,
}

#[repr(C)]
struct PwBuffer {
    buffer: *mut SpaBuffer,
    user_data: *mut c_void,
    size: u64,
    requested: u64,
    time: u64,
}

#[repr(C)]
struct PwStreamEvents {
    version: u32,
    destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    state_changed: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    control_info: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>,
    io_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32)>,
    param_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *const SpaPod)>,
    add_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut PwBuffer)>,
    remove_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut PwBuffer)>,
    process: Option<unsafe extern "C" fn(*mut c_void)>,
    drained: Option<unsafe extern "C" fn(*mut c_void)>,
    command: Option<unsafe extern "C" fn(*mut c_void, *const c_void)>,
    trigger_done: Option<unsafe extern "C" fn(*mut c_void)>,
}

const PW_VERSION_STREAM_EVENTS: u32 = 2;
const PW_DIRECTION_INPUT: c_int = 0;
const PW_STREAM_FLAG_AUTOCONNECT: c_uint = 1 << 0;
const PW_STREAM_FLAG_MAP_BUFFERS: c_uint = 1 << 2;

const PW_STREAM_STATE_ERROR: c_int = -1;
const PW_STREAM_STATE_UNCONNECTED: c_int = 0;
const PW_STREAM_STATE_STREAMING: c_int = 3;

// SPA POD & Video format constants (SPA 0.2 stable ABI)
const SPA_TYPE_ID: u32 = 3;
const SPA_TYPE_INT: u32 = 4;
const SPA_TYPE_RECTANGLE: u32 = 10;
const SPA_TYPE_FRACTION: u32 = 11;
const SPA_TYPE_OBJECT: u32 = 15;
const SPA_TYPE_CHOICE: u32 = 19;

const SPA_TYPE_OBJECT_FORMAT: u32 = 0x40003;
const SPA_TYPE_OBJECT_PARAM_BUFFERS: u32 = 0x40004;

const SPA_PARAM_ENUM_FORMAT: u32 = 3;
const SPA_PARAM_FORMAT: u32 = 4;
const SPA_PARAM_BUFFERS: u32 = 5;

const SPA_CHOICE_RANGE: u32 = 1;
const SPA_CHOICE_ENUM: u32 = 3;
const SPA_CHOICE_FLAGS: u32 = 4;

const SPA_FORMAT_MEDIA_TYPE: u32 = 1;
const SPA_FORMAT_MEDIA_SUBTYPE: u32 = 2;
const SPA_FORMAT_VIDEO_FORMAT: u32 = 0x20001;
const SPA_FORMAT_VIDEO_SIZE: u32 = 0x20003;
const SPA_FORMAT_VIDEO_FRAMERATE: u32 = 0x20004;

const SPA_MEDIA_TYPE_VIDEO: u32 = 2;
const SPA_MEDIA_SUBTYPE_RAW: u32 = 1;

const SPA_VIDEO_FORMAT_RGBX: u32 = 7;
const SPA_VIDEO_FORMAT_BGRX: u32 = 8;
const SPA_VIDEO_FORMAT_RGBA: u32 = 11;
const SPA_VIDEO_FORMAT_BGRA: u32 = 12;

const SPA_DATA_MEM_PTR: u32 = 1;
const SPA_DATA_MEM_FD: u32 = 2;
const SPA_PARAM_BUFFERS_DATA_TYPE: u32 = 6;
const SPA_CHUNK_FLAG_CORRUPTED: i32 = 1;

struct PwApi {
    pw_init: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char),
    pw_main_loop_new: unsafe extern "C" fn(*const SpaDict) -> *mut PwMainLoop,
    pw_main_loop_destroy: unsafe extern "C" fn(*mut PwMainLoop),
    pw_main_loop_get_loop: unsafe extern "C" fn(*mut PwMainLoop) -> *mut PwLoop,
    pw_main_loop_run: unsafe extern "C" fn(*mut PwMainLoop) -> c_int,
    pw_main_loop_quit: unsafe extern "C" fn(*mut PwMainLoop) -> c_int,
    pw_context_new: unsafe extern "C" fn(*mut PwLoop, *mut PwProperties, usize) -> *mut PwContext,
    pw_context_destroy: unsafe extern "C" fn(*mut PwContext),
    pw_context_connect_fd:
        unsafe extern "C" fn(*mut PwContext, c_int, *mut PwProperties, usize) -> *mut PwCore,
    pw_core_disconnect: unsafe extern "C" fn(*mut PwCore) -> c_int,
    pw_properties_new: unsafe extern "C" fn(*const c_char, ...) -> *mut PwProperties,
    pw_stream_new:
        unsafe extern "C" fn(*mut PwCore, *const c_char, *mut PwProperties) -> *mut PwStream,
    pw_stream_destroy: unsafe extern "C" fn(*mut PwStream),
    pw_stream_add_listener: unsafe extern "C" fn(
        *mut PwStream,
        *mut SpaHook,
        *const PwStreamEvents,
        *mut c_void,
    ),
    pw_stream_connect: unsafe extern "C" fn(
        *mut PwStream,
        c_int,
        u32,
        c_uint,
        *mut *const SpaPod,
        u32,
    ) -> c_int,
    pw_stream_disconnect: unsafe extern "C" fn(*mut PwStream) -> c_int,
    pw_stream_dequeue_buffer: unsafe extern "C" fn(*mut PwStream) -> *mut PwBuffer,
    pw_stream_queue_buffer: unsafe extern "C" fn(*mut PwStream, *mut PwBuffer) -> c_int,
    pw_stream_update_params:
        unsafe extern "C" fn(*mut PwStream, *mut *const SpaPod, u32) -> c_int,
}

unsafe impl Send for PwApi {}
unsafe impl Sync for PwApi {}

static PW_API: OnceLock<Result<PwApi, String>> = OnceLock::new();

fn dl_err() -> String {
    let e = unsafe { dlerror() };
    if e.is_null() {
        "unknown dlopen/dlsym error".to_string()
    } else {
        unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
    }
}

fn load_pw_api() -> Result<&'static PwApi, String> {
    let res = PW_API.get_or_init(|| {
        let lib_name = CString::new("libpipewire-0.3.so.0").unwrap();
        let handle = unsafe { dlopen(lib_name.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return Err(format!("could not load libpipewire-0.3.so.0: {}", dl_err()));
        }
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let cname = CString::new($name).unwrap();
                let ptr = unsafe { dlsym(handle, cname.as_ptr()) };
                if ptr.is_null() {
                    return Err(format!("missing PipeWire symbol {}: {}", $name, dl_err()));
                }
                unsafe { std::mem::transmute::<*mut c_void, $ty>(ptr) }
            }};
        }
        let api = PwApi {
            pw_init: sym!("pw_init", unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char)),
            pw_main_loop_new: sym!(
                "pw_main_loop_new",
                unsafe extern "C" fn(*const SpaDict) -> *mut PwMainLoop
            ),
            pw_main_loop_destroy: sym!(
                "pw_main_loop_destroy",
                unsafe extern "C" fn(*mut PwMainLoop)
            ),
            pw_main_loop_get_loop: sym!(
                "pw_main_loop_get_loop",
                unsafe extern "C" fn(*mut PwMainLoop) -> *mut PwLoop
            ),
            pw_main_loop_run: sym!(
                "pw_main_loop_run",
                unsafe extern "C" fn(*mut PwMainLoop) -> c_int
            ),
            pw_main_loop_quit: sym!(
                "pw_main_loop_quit",
                unsafe extern "C" fn(*mut PwMainLoop) -> c_int
            ),
            pw_context_new: sym!(
                "pw_context_new",
                unsafe extern "C" fn(*mut PwLoop, *mut PwProperties, usize) -> *mut PwContext
            ),
            pw_context_destroy: sym!(
                "pw_context_destroy",
                unsafe extern "C" fn(*mut PwContext)
            ),
            pw_context_connect_fd: sym!(
                "pw_context_connect_fd",
                unsafe extern "C" fn(
                    *mut PwContext,
                    c_int,
                    *mut PwProperties,
                    usize,
                ) -> *mut PwCore
            ),
            pw_core_disconnect: sym!(
                "pw_core_disconnect",
                unsafe extern "C" fn(*mut PwCore) -> c_int
            ),
            pw_properties_new: sym!(
                "pw_properties_new",
                unsafe extern "C" fn(*const c_char, ...) -> *mut PwProperties
            ),
            pw_stream_new: sym!(
                "pw_stream_new",
                unsafe extern "C" fn(
                    *mut PwCore,
                    *const c_char,
                    *mut PwProperties,
                ) -> *mut PwStream
            ),
            pw_stream_destroy: sym!("pw_stream_destroy", unsafe extern "C" fn(*mut PwStream)),
            pw_stream_add_listener: sym!(
                "pw_stream_add_listener",
                unsafe extern "C" fn(
                    *mut PwStream,
                    *mut SpaHook,
                    *const PwStreamEvents,
                    *mut c_void,
                )
            ),
            pw_stream_connect: sym!(
                "pw_stream_connect",
                unsafe extern "C" fn(
                    *mut PwStream,
                    c_int,
                    u32,
                    c_uint,
                    *mut *const SpaPod,
                    u32,
                ) -> c_int
            ),
            pw_stream_disconnect: sym!(
                "pw_stream_disconnect",
                unsafe extern "C" fn(*mut PwStream) -> c_int
            ),
            pw_stream_dequeue_buffer: sym!(
                "pw_stream_dequeue_buffer",
                unsafe extern "C" fn(*mut PwStream) -> *mut PwBuffer
            ),
            pw_stream_queue_buffer: sym!(
                "pw_stream_queue_buffer",
                unsafe extern "C" fn(*mut PwStream, *mut PwBuffer) -> c_int
            ),
            pw_stream_update_params: sym!(
                "pw_stream_update_params",
                unsafe extern "C" fn(*mut PwStream, *mut *const SpaPod, u32) -> c_int
            ),
        };
        unsafe {
            (api.pw_init)(ptr::null_mut(), ptr::null_mut());
        }
        Ok(api)
    });
    res.as_ref().map_err(Clone::clone)
}

// ---------------------------------------------------------------------------
// Pixel format negotiation & conversion to BGRA Frame
// ---------------------------------------------------------------------------

/// Supported CPU-readable raw video formats negotiated over PipeWire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoFormat {
    Bgrx,
    Bgra,
    Rgbx,
    Rgba,
}

impl VideoFormat {
    pub fn from_spa(id: u32) -> Option<Self> {
        match id {
            SPA_VIDEO_FORMAT_BGRX => Some(Self::Bgrx),
            SPA_VIDEO_FORMAT_BGRA => Some(Self::Bgra),
            SPA_VIDEO_FORMAT_RGBX => Some(Self::Rgbx),
            SPA_VIDEO_FORMAT_RGBA => Some(Self::Rgba),
            _ => None,
        }
    }
}

/// Convert a raw CPU-mapped PipeWire video buffer (with arbitrary row `stride`) into a tightly
/// packed BGRA `kalino_agent_core::frame::Frame`.
pub fn convert_frame(
    src: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    format: VideoFormat,
) -> Result<Frame, String> {
    if width == 0 || height == 0 {
        return Err(format!("invalid video dimensions {width}x{height}"));
    }
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| "video row byte count overflow".to_string())?;
    if stride < row_bytes {
        return Err(format!(
            "stride {stride} smaller than row width {row_bytes} ({width}px * 4)"
        ));
    }
    let min_bytes = (height - 1)
        .checked_mul(stride)
        .and_then(|n| n.checked_add(row_bytes))
        .ok_or_else(|| "video buffer size overflow".to_string())?;
    if src.len() < min_bytes {
        return Err(format!(
            "video buffer too small: {} bytes < required {min_bytes} bytes ({width}x{height}, stride {stride})",
            src.len()
        ));
    }

    let total = row_bytes
        .checked_mul(height)
        .ok_or_else(|| "frame buffer size overflow".to_string())?;
    let mut pixels = vec![0u8; total];

    for y in 0..height {
        let srow = &src[y * stride..y * stride + row_bytes];
        let drow = &mut pixels[y * row_bytes..(y + 1) * row_bytes];
        match format {
            VideoFormat::Bgra => {
                drow.copy_from_slice(srow);
            }
            VideoFormat::Bgrx => {
                drow.copy_from_slice(srow);
                for px in drow.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
            }
            VideoFormat::Rgba => {
                for (s, d) in srow.as_chunks::<4>().0.iter().zip(drow.as_chunks_mut::<4>().0) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
            }
            VideoFormat::Rgbx => {
                for (s, d) in srow.as_chunks::<4>().0.iter().zip(drow.as_chunks_mut::<4>().0) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
        }
    }

    Frame::new(width, height, pixels)
}

// ---------------------------------------------------------------------------
// Minimal 8-byte-aligned SPA POD builder & parser
// ---------------------------------------------------------------------------

struct PodBuilder {
    buf: Vec<u8>,
}

impl PodBuilder {
    fn new() -> Self {
        Self { buf: Vec::with_capacity(256) }
    }

    fn push_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_ne_bytes());
    }

    fn push_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_ne_bytes());
    }

    fn pad8(&mut self) {
        while !self.buf.len().is_multiple_of(8) {
            self.buf.push(0);
        }
    }

    fn object(&mut self, obj_type: u32, obj_id: u32, f: impl FnOnce(&mut Self)) {
        let start = self.buf.len();
        self.push_u32(0); // size placeholder
        self.push_u32(SPA_TYPE_OBJECT);
        self.push_u32(obj_type);
        self.push_u32(obj_id);
        f(self);
        let size = (self.buf.len() - start - 8) as u32;
        self.buf[start..start + 4].copy_from_slice(&size.to_ne_bytes());
        self.pad8();
    }

    fn prop_id(&mut self, key: u32, val: u32) {
        self.push_u32(key);
        self.push_u32(0); // flags
        self.push_u32(4); // pod size
        self.push_u32(SPA_TYPE_ID);
        self.push_u32(val);
        self.pad8();
    }

    fn prop_choice_ids(&mut self, key: u32, choice_type: u32, vals: &[u32]) {
        self.push_u32(key);
        self.push_u32(0); // flags
        let body_size = 16 + (vals.len() as u32) * 4;
        self.push_u32(body_size);
        self.push_u32(SPA_TYPE_CHOICE);
        self.push_u32(choice_type);
        self.push_u32(0); // choice flags
        self.push_u32(4); // child size
        self.push_u32(SPA_TYPE_ID);
        for &v in vals {
            self.push_u32(v);
        }
        self.pad8();
    }

    fn prop_choice_ints(&mut self, key: u32, choice_type: u32, vals: &[i32]) {
        self.push_u32(key);
        self.push_u32(0);
        let body_size = 16 + (vals.len() as u32) * 4;
        self.push_u32(body_size);
        self.push_u32(SPA_TYPE_CHOICE);
        self.push_u32(choice_type);
        self.push_u32(0);
        self.push_u32(4);
        self.push_u32(SPA_TYPE_INT);
        for &v in vals {
            self.push_i32(v);
        }
        self.pad8();
    }

    fn prop_choice_rectangles(&mut self, key: u32, choice_type: u32, rects: &[(u32, u32)]) {
        self.push_u32(key);
        self.push_u32(0);
        let body_size = 16 + (rects.len() as u32) * 8;
        self.push_u32(body_size);
        self.push_u32(SPA_TYPE_CHOICE);
        self.push_u32(choice_type);
        self.push_u32(0);
        self.push_u32(8);
        self.push_u32(SPA_TYPE_RECTANGLE);
        for &(w, h) in rects {
            self.push_u32(w);
            self.push_u32(h);
        }
        self.pad8();
    }

    fn prop_choice_fractions(&mut self, key: u32, choice_type: u32, fracs: &[(u32, u32)]) {
        self.push_u32(key);
        self.push_u32(0);
        let body_size = 16 + (fracs.len() as u32) * 8;
        self.push_u32(body_size);
        self.push_u32(SPA_TYPE_CHOICE);
        self.push_u32(choice_type);
        self.push_u32(0);
        self.push_u32(8);
        self.push_u32(SPA_TYPE_FRACTION);
        for &(n, d) in fracs {
            self.push_u32(n);
            self.push_u32(d);
        }
        self.pad8();
    }

    fn into_aligned_words(self) -> Vec<u64> {
        let mut words = Vec::with_capacity(self.buf.len().div_ceil(8));
        for chunk in self.buf.chunks(8) {
            let mut arr = [0u8; 8];
            arr[..chunk.len()].copy_from_slice(chunk);
            words.push(u64::from_ne_bytes(arr));
        }
        words
    }
}

/// Build the `SPA_PARAM_EnumFormat` POD advertising CPU-readable BGRA/BGRx/RGBA/RGBx raw video.
pub(crate) fn build_enum_format_pod() -> Vec<u64> {
    let mut b = PodBuilder::new();
    b.object(SPA_TYPE_OBJECT_FORMAT, SPA_PARAM_ENUM_FORMAT, |o| {
        o.prop_id(SPA_FORMAT_MEDIA_TYPE, SPA_MEDIA_TYPE_VIDEO);
        o.prop_id(SPA_FORMAT_MEDIA_SUBTYPE, SPA_MEDIA_SUBTYPE_RAW);
        // Default first (BGRx), followed by alternatives (BGRA, RGBx, RGBA).
        o.prop_choice_ids(
            SPA_FORMAT_VIDEO_FORMAT,
            SPA_CHOICE_ENUM,
            &[
                SPA_VIDEO_FORMAT_BGRX,
                SPA_VIDEO_FORMAT_BGRX,
                SPA_VIDEO_FORMAT_BGRA,
                SPA_VIDEO_FORMAT_RGBX,
                SPA_VIDEO_FORMAT_RGBA,
            ],
        );
        o.prop_choice_rectangles(
            SPA_FORMAT_VIDEO_SIZE,
            SPA_CHOICE_RANGE,
            &[(1920, 1080), (1, 1), (16384, 16384)],
        );
        o.prop_choice_fractions(
            SPA_FORMAT_VIDEO_FRAMERATE,
            SPA_CHOICE_RANGE,
            &[(0, 1), (0, 1), (120, 1)],
        );
    });
    b.into_aligned_words()
}

/// Build the `SPA_PARAM_Buffers` POD requesting CPU-mappable MemFd or MemPtr buffers.
pub(crate) fn build_buffers_param_pod() -> Vec<u64> {
    let mut b = PodBuilder::new();
    let mask = ((1u32 << SPA_DATA_MEM_FD) | (1u32 << SPA_DATA_MEM_PTR)) as i32;
    b.object(SPA_TYPE_OBJECT_PARAM_BUFFERS, SPA_PARAM_BUFFERS, |o| {
        o.prop_choice_ints(SPA_PARAM_BUFFERS_DATA_TYPE, SPA_CHOICE_FLAGS, &[mask]);
    });
    b.into_aligned_words()
}

fn read_u32(bytes: &[u8], off: usize) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_ne_bytes(slice))
}

fn align8(n: usize) -> usize {
    (n + 7) & !7
}

/// Parse a `SPA_PARAM_Format` POD to extract the negotiated `(VideoFormat, width, height)`.
pub(crate) fn parse_video_format_pod(bytes: &[u8]) -> Option<(VideoFormat, u32, u32)> {
    if bytes.len() < 16 {
        return None;
    }
    let obj_size = read_u32(bytes, 0)? as usize;
    let pod_type = read_u32(bytes, 4)?;
    if pod_type != SPA_TYPE_OBJECT || bytes.len() < 8 + obj_size {
        return None;
    }
    let obj_type = read_u32(bytes, 8)?;
    if obj_type != SPA_TYPE_OBJECT_FORMAT {
        return None;
    }

    let mut format: Option<VideoFormat> = None;
    let mut size: Option<(u32, u32)> = None;

    let end = 8 + obj_size;
    let mut pos = 16; // after pod header (8) + object type/id (8)
    while pos + 16 <= end {
        let prop_key = read_u32(bytes, pos)?;
        let _prop_flags = read_u32(bytes, pos + 4)?;
        let val_size = read_u32(bytes, pos + 8)? as usize;
        let val_type = read_u32(bytes, pos + 12)?;
        let val_body = pos + 16;
        if val_body + val_size > end {
            break;
        }
        match prop_key {
            SPA_FORMAT_VIDEO_FORMAT => {
                let id = if val_type == SPA_TYPE_ID && val_size >= 4 {
                    read_u32(bytes, val_body)
                } else if val_type == SPA_TYPE_CHOICE && val_size >= 20 {
                    // choice header (8) + child pod header (8) + first element (4)
                    read_u32(bytes, val_body + 16)
                } else {
                    None
                };
                if let Some(f) = id.and_then(VideoFormat::from_spa) {
                    format = Some(f);
                }
            }
            SPA_FORMAT_VIDEO_SIZE => {
                let rect = if val_type == SPA_TYPE_RECTANGLE && val_size >= 8 {
                    Some((read_u32(bytes, val_body)?, read_u32(bytes, val_body + 4)?))
                } else if val_type == SPA_TYPE_CHOICE && val_size >= 24 {
                    Some((
                        read_u32(bytes, val_body + 16)?,
                        read_u32(bytes, val_body + 20)?,
                    ))
                } else {
                    None
                };
                if let Some((w, h)) = rect {
                    if w > 0 && h > 0 {
                        size = Some((w, h));
                    }
                }
            }
            _ => {}
        }
        pos = val_body + align8(val_size);
    }

    let (w, h) = size?;
    Some((format?, w, h))
}

// ---------------------------------------------------------------------------
// Shared latest-frame cache & dimensions
// ---------------------------------------------------------------------------

struct CacheInner {
    frame: Option<Frame>,
    frame_seq: u64,
    logical_size: Option<(u32, u32)>,
    stream_size: Option<(u32, u32)>,
    position: (i32, i32),
    streaming: bool,
}

/// Thread-safe cache of the latest PipeWire frame and negotiated/logical screen dimensions.
pub struct FrameCache {
    inner: Mutex<CacheInner>,
    cond: Condvar,
    pub redraws: Arc<Redraws>,
}

impl FrameCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(CacheInner {
                frame: None,
                frame_seq: 0,
                logical_size: None,
                stream_size: None,
                position: (0, 0),
                streaming: false,
            }),
            cond: Condvar::new(),
            redraws: Arc::new(Redraws::new()),
        }
    }

    pub fn set_logical_size(&self, size: Option<(u32, u32)>) {
        self.inner.lock().unwrap().logical_size = size.filter(|&(w, h)| w > 0 && h > 0);
    }

    pub fn set_position(&self, position: (i32, i32)) {
        self.inner.lock().unwrap().position = position;
    }

    pub fn screen_origin(&self) -> (i32, i32) {
        self.inner.lock().unwrap().position
    }

    pub fn set_stream_size(&self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.inner.lock().unwrap().stream_size = Some((width, height));
        }
    }

    pub fn set_streaming(&self, streaming: bool) {
        self.inner.lock().unwrap().streaming = streaming;
        self.cond.notify_all();
    }

    pub fn update_frame(&self, frame: Frame) {
        {
            let mut s = self.inner.lock().unwrap();
            if frame.width > 0 && frame.height > 0 {
                s.stream_size = Some((frame.width as u32, frame.height as u32));
            }
            s.frame = Some(frame);
            s.frame_seq = s.frame_seq.wrapping_add(1);
        }
        self.cond.notify_all();
        self.redraws.note(&[]);
    }

    pub fn clear(&self) {
        let mut s = self.inner.lock().unwrap();
        s.frame = None;
        s.frame_seq = 0;
        s.logical_size = None;
        s.stream_size = None;
        s.position = (0, 0);
        s.streaming = false;
        self.cond.notify_all();
    }

    /// Monotonic sequence number of the latest cached frame (0 before any frame arrives).
    pub fn frame_seq(&self) -> u64 {
        self.inner.lock().unwrap().frame_seq
    }

    /// Whether the cache currently holds a frame or the PipeWire stream is actively streaming.
    pub fn has_frame_or_streaming(&self) -> bool {
        let s = self.inner.lock().unwrap();
        s.frame.is_some() || s.streaming
    }

    /// Wait up to `wait` for a frame strictly newer than `seq`, returning `None` on timeout.
    pub fn wait_newer_than(&self, seq: u64, wait: Duration) -> Option<Frame> {
        let guard = self.inner.lock().unwrap();
        if guard.frame_seq != seq && guard.frame.is_some() {
            return guard.frame.clone();
        }
        if wait.is_zero() {
            return None;
        }
        let (guard, _) = self
            .cond
            .wait_timeout_while(guard, wait, |s| s.frame_seq == seq)
            .unwrap();
        if guard.frame_seq != seq {
            guard.frame.clone()
        } else {
            None
        }
    }

    /// Return the latest cached frame, waiting up to `wait` if none has arrived yet.
    pub fn latest(&self, wait: Duration) -> Option<Frame> {
        let guard = self.inner.lock().unwrap();
        if let Some(ref f) = guard.frame {
            return Some(f.clone());
        }
        if wait.is_zero() {
            return None;
        }
        let (guard, _) = self
            .cond
            .wait_timeout_while(guard, wait, |s| s.frame.is_none() && s.streaming)
            .unwrap();
        guard.frame.clone()
    }

    /// Logical screen dimensions `(width, height, scale)` from Portal / PipeWire negotiation.
    ///
    /// Handles integer (1x, 2x) and fractional (1.25x, 1.5x, 1.75x) HiDPI scaling by averaging
    /// horizontal and vertical physical-to-logical ratios (minimizing integer rounding jitter)
    /// and updates immediately when PipeWire renegotiates `SPA_PARAM_Format`.
    pub fn screen_size(&self) -> (f64, f64, f64) {
        let s = self.inner.lock().unwrap();
        match (s.logical_size, s.stream_size) {
            (Some((lw, lh)), Some((pw, ph))) if lw > 0 && lh > 0 => {
                let scale = if pw > 0 && ph > 0 {
                    let sx = pw as f64 / lw as f64;
                    let sy = ph as f64 / lh as f64;
                    ((sx + sy) * 0.5).max(1.0)
                } else {
                    1.0
                };
                (lw as f64, lh as f64, scale)
            }
            (Some((lw, lh)), None) if lw > 0 && lh > 0 => (lw as f64, lh as f64, 1.0),
            (None, Some((pw, ph))) if pw > 0 && ph > 0 => (pw as f64, ph as f64, 1.0),
            _ => (0.0, 0.0, 1.0),
        }
    }
}

// ---------------------------------------------------------------------------
// PipeWire background main loop & callbacks
// ---------------------------------------------------------------------------

struct StreamContext {
    api: &'static PwApi,
    stream: *mut PwStream,
    cache: Arc<FrameCache>,
    on_ready: Arc<dyn Fn() + Send + Sync>,
    on_error: Arc<dyn Fn() + Send + Sync>,
    ready_notified: AtomicBool,
    format: Option<VideoFormat>,
    width: u32,
    height: u32,
}

static STREAM_EVENTS: PwStreamEvents = PwStreamEvents {
    version: PW_VERSION_STREAM_EVENTS,
    destroy: None,
    state_changed: Some(on_state_changed),
    control_info: None,
    io_changed: None,
    param_changed: Some(on_param_changed),
    add_buffer: None,
    remove_buffer: None,
    process: Some(on_process),
    drained: None,
    command: None,
    trigger_done: None,
};

unsafe extern "C" fn on_state_changed(
    data: *mut c_void,
    old: c_int,
    state: c_int,
    error: *const c_char,
) {
    if data.is_null() {
        return;
    }
    let ctx = unsafe { &mut *(data as *mut StreamContext) };
    match state {
        PW_STREAM_STATE_STREAMING => {
            ctx.cache.set_streaming(true);
            if !ctx.ready_notified.swap(true, Ordering::SeqCst) {
                (ctx.on_ready)();
            }
        }
        PW_STREAM_STATE_ERROR => {
            let msg = if error.is_null() {
                "unknown PipeWire stream error".to_string()
            } else {
                unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned()
            };
            eprintln!("kalino-agent: PipeWire stream error: {msg}");
            ctx.cache.set_streaming(false);
            (ctx.on_error)();
        }
        PW_STREAM_STATE_UNCONNECTED if old == PW_STREAM_STATE_STREAMING => {
            ctx.cache.set_streaming(false);
            (ctx.on_error)();
        }
        _ => {}
    }
}

unsafe extern "C" fn on_param_changed(data: *mut c_void, id: u32, param: *const SpaPod) {
    if data.is_null() || param.is_null() || id != SPA_PARAM_FORMAT {
        return;
    }
    let ctx = unsafe { &mut *(data as *mut StreamContext) };
    let pod_size = unsafe { (*param).size } as usize;
    let total = 8usize.saturating_add(pod_size);
    let bytes = unsafe { std::slice::from_raw_parts(param as *const u8, total) };
    if let Some((fmt, w, h)) = parse_video_format_pod(bytes) {
        ctx.format = Some(fmt);
        ctx.width = w;
        ctx.height = h;
        ctx.cache.set_stream_size(w, h);

        // Request CPU-readable MemFd / MemPtr buffers for the negotiated format.
        let buf_pod = build_buffers_param_pod();
        let mut params = [buf_pod.as_ptr() as *const SpaPod];
        unsafe {
            (ctx.api.pw_stream_update_params)(ctx.stream, params.as_mut_ptr(), 1);
        }
    }
}

unsafe extern "C" fn on_process(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    let ctx = unsafe { &mut *(data as *mut StreamContext) };
    if ctx.stream.is_null() {
        return;
    }

    // Drain queued buffers so we always keep the latest frame and never fall behind.
    let mut latest: *mut PwBuffer = ptr::null_mut();
    loop {
        let next = unsafe { (ctx.api.pw_stream_dequeue_buffer)(ctx.stream) };
        if next.is_null() {
            break;
        }
        if !latest.is_null() {
            unsafe {
                (ctx.api.pw_stream_queue_buffer)(ctx.stream, latest);
            }
        }
        latest = next;
    }
    if latest.is_null() {
        return;
    }

    let (Some(fmt), w, h) = (ctx.format, ctx.width as usize, ctx.height as usize) else {
        unsafe {
            (ctx.api.pw_stream_queue_buffer)(ctx.stream, latest);
        }
        return;
    };

    let spa_buf = unsafe { (*latest).buffer };
    if !spa_buf.is_null() && unsafe { (*spa_buf).n_datas } > 0 && !unsafe { (*spa_buf).datas }.is_null() {
        let d = unsafe { &*(*spa_buf).datas };
        if !d.data.is_null() && !d.chunk.is_null() {
            let chunk = unsafe { &*d.chunk };
            if (chunk.flags & SPA_CHUNK_FLAG_CORRUPTED) == 0 && chunk.size > 0 {
                let offset = chunk.offset as usize;
                let avail = (d.maxsize as usize).saturating_sub(offset);
                let len = (chunk.size as usize).min(avail);
                let stride = if chunk.stride > 0 {
                    chunk.stride as usize
                } else {
                    w.saturating_mul(4)
                };
                if len > 0 {
                    let slice = unsafe {
                        std::slice::from_raw_parts((d.data as *const u8).add(offset), len)
                    };
                    if let Ok(frame) = convert_frame(slice, w, h, stride, fmt) {
                        ctx.cache.update_frame(frame);
                        if !ctx.ready_notified.swap(true, Ordering::SeqCst) {
                            (ctx.on_ready)();
                        }
                    }
                }
            }
        }
    }

    unsafe {
        (ctx.api.pw_stream_queue_buffer)(ctx.stream, latest);
    }
}

/// Handle to a running PipeWire capture thread; stops cleanly on `stop()` or `Drop`.
pub struct PipeWireCapture {
    api: &'static PwApi,
    main_loop: Arc<AtomicPtr<PwMainLoop>>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PipeWireCapture {
    pub fn start(
        fd: OwnedFd,
        node_id: u32,
        cache: Arc<FrameCache>,
        on_ready: Arc<dyn Fn() + Send + Sync>,
        on_error: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let api = load_pw_api()?;
        let main_loop = Arc::new(AtomicPtr::new(ptr::null_mut()));
        let stopped = Arc::new(AtomicBool::new(false));
        let loop_ref = main_loop.clone();
        let stopped_ref = stopped.clone();
        let raw_fd = std::os::fd::OwnedFd::from(fd).into_raw_fd();

        let thread = std::thread::Builder::new()
            .name("kalino-pipewire".into())
            .spawn(move || {
                run_loop(api, raw_fd, node_id, cache, on_ready, on_error, loop_ref, stopped_ref);
            })
            .map_err(|e| format!("spawn PipeWire thread: {e}"))?;

        Ok(Self { api, main_loop, stopped, thread: Some(thread) })
    }

    pub fn stop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        let lp = self.main_loop.load(Ordering::SeqCst);
        if !lp.is_null() {
            unsafe {
                (self.api.pw_main_loop_quit)(lp);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PipeWireCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_loop(
    api: &'static PwApi,
    raw_fd: c_int,
    node_id: u32,
    cache: Arc<FrameCache>,
    on_ready: Arc<dyn Fn() + Send + Sync>,
    on_error: Arc<dyn Fn() + Send + Sync>,
    loop_slot: Arc<AtomicPtr<PwMainLoop>>,
    stopped: Arc<AtomicBool>,
) {
    let ml = unsafe { (api.pw_main_loop_new)(ptr::null()) };
    if ml.is_null() {
        eprintln!("kalino-agent: pw_main_loop_new failed");
        on_error();
        return;
    }
    loop_slot.store(ml, Ordering::SeqCst);
    if stopped.load(Ordering::SeqCst) {
        loop_slot.store(ptr::null_mut(), Ordering::SeqCst);
        unsafe { (api.pw_main_loop_destroy)(ml) };
        return;
    }

    let pw_loop = unsafe { (api.pw_main_loop_get_loop)(ml) };
    let ctx = unsafe { (api.pw_context_new)(pw_loop, ptr::null_mut(), 0) };
    if ctx.is_null() {
        eprintln!("kalino-agent: pw_context_new failed");
        loop_slot.store(ptr::null_mut(), Ordering::SeqCst);
        unsafe { (api.pw_main_loop_destroy)(ml) };
        on_error();
        return;
    }

    let core = unsafe { (api.pw_context_connect_fd)(ctx, raw_fd, ptr::null_mut(), 0) };
    if core.is_null() {
        eprintln!("kalino-agent: pw_context_connect_fd failed");
        loop_slot.store(ptr::null_mut(), Ordering::SeqCst);
        unsafe {
            (api.pw_context_destroy)(ctx);
            (api.pw_main_loop_destroy)(ml);
        }
        on_error();
        return;
    }

    let k_type = CString::new("media.type").unwrap();
    let v_video = CString::new("Video").unwrap();
    let k_cat = CString::new("media.category").unwrap();
    let v_cap = CString::new("Capture").unwrap();
    let k_role = CString::new("media.role").unwrap();
    let v_screen = CString::new("Screen").unwrap();
    let stream_name = CString::new("kalino-screen").unwrap();

    let props = unsafe {
        (api.pw_properties_new)(
            k_type.as_ptr(),
            v_video.as_ptr(),
            k_cat.as_ptr(),
            v_cap.as_ptr(),
            k_role.as_ptr(),
            v_screen.as_ptr(),
            ptr::null::<c_char>(),
        )
    };
    let stream = unsafe { (api.pw_stream_new)(core, stream_name.as_ptr(), props) };
    if stream.is_null() {
        eprintln!("kalino-agent: pw_stream_new failed");
        loop_slot.store(ptr::null_mut(), Ordering::SeqCst);
        unsafe {
            (api.pw_core_disconnect)(core);
            (api.pw_context_destroy)(ctx);
            (api.pw_main_loop_destroy)(ml);
        }
        on_error();
        return;
    }

    let mut stream_ctx = Box::new(StreamContext {
        api,
        stream,
        cache: cache.clone(),
        on_ready,
        on_error: on_error.clone(),
        ready_notified: AtomicBool::new(false),
        format: None,
        width: 0,
        height: 0,
    });
    let mut listener = SpaHook::zeroed();
    unsafe {
        (api.pw_stream_add_listener)(
            stream,
            &mut listener,
            &STREAM_EVENTS,
            (&mut *stream_ctx as *mut StreamContext).cast(),
        );
    }

    let format_pod = build_enum_format_pod();
    let mut params = [format_pod.as_ptr() as *const SpaPod];
    let rc = unsafe {
        (api.pw_stream_connect)(
            stream,
            PW_DIRECTION_INPUT,
            node_id,
            PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS,
            params.as_mut_ptr(),
            1,
        )
    };
    if rc < 0 {
        eprintln!("kalino-agent: pw_stream_connect failed ({rc})");
        on_error();
    } else if !stopped.load(Ordering::SeqCst) {
        unsafe {
            (api.pw_main_loop_run)(ml);
        }
    }

    cache.set_streaming(false);
    loop_slot.store(ptr::null_mut(), Ordering::SeqCst);
    unsafe {
        (api.pw_stream_disconnect)(stream);
        (api.pw_stream_destroy)(stream);
        (api.pw_core_disconnect)(core);
        (api.pw_context_destroy)(ctx);
        (api.pw_main_loop_destroy)(ml);
    }
    drop(stream_ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_bgrx_with_row_stride_padding_sets_opaque_alpha() {
        // 2x2 image, row_bytes = 8, stride = 12 (4 bytes padding per row)
        let src = [
            // row 0: px(0,0) BGRx=(10,20,30,0), px(1,0) BGRx=(40,50,60,0), pad(0,0,0,0)
            10, 20, 30, 0, 40, 50, 60, 0, 0xaa, 0xbb, 0xcc, 0xdd,
            // row 1: px(0,1) BGRx=(70,80,90,0), px(1,1) BGRx=(100,110,120,0), pad
            70, 80, 90, 0, 100, 110, 120, 0, 0x11, 0x22, 0x33, 0x44,
        ];
        let frame = convert_frame(&src, 2, 2, 12, VideoFormat::Bgrx).unwrap();
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 2);
        assert_eq!(
            frame.pixels,
            vec![
                10, 20, 30, 255, 40, 50, 60, 255,
                70, 80, 90, 255, 100, 110, 120, 255,
            ]
        );
    }

    #[test]
    fn convert_rgba_and_rgbx_swaps_red_and_blue_channels() {
        // 2x1 RGBA: (R=1,G=2,B=3,A=128), (R=10,G=20,B=30,A=255)
        let src = [1, 2, 3, 128, 10, 20, 30, 255];
        let rgba = convert_frame(&src, 2, 1, 8, VideoFormat::Rgba).unwrap();
        assert_eq!(rgba.pixels, vec![3, 2, 1, 128, 30, 20, 10, 255]);

        let rgbx = convert_frame(&src, 2, 1, 8, VideoFormat::Rgbx).unwrap();
        assert_eq!(rgbx.pixels, vec![3, 2, 1, 255, 30, 20, 10, 255]);
    }

    #[test]
    fn convert_bgra_preserves_pixels_and_rejects_short_stride_or_buffer() {
        let src = [5, 6, 7, 200, 8, 9, 10, 250];
        let bgra = convert_frame(&src, 2, 1, 8, VideoFormat::Bgra).unwrap();
        assert_eq!(bgra.pixels, src);

        assert!(convert_frame(&src, 2, 1, 4, VideoFormat::Bgra).is_err());
        assert!(convert_frame(&src[..4], 2, 1, 8, VideoFormat::Bgra).is_err());
        assert!(convert_frame(&src, 0, 1, 8, VideoFormat::Bgra).is_err());
    }

    #[test]
    fn spa_pod_enum_format_and_parse_round_trip() {
        let words = build_enum_format_pod();
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
        let parsed = parse_video_format_pod(&bytes).expect("enum format pod should parse");
        assert_eq!(parsed, (VideoFormat::Bgrx, 1920, 1080));

        // Plain (non-choice) negotiated SPA_PARAM_Format pod
        let mut b = PodBuilder::new();
        b.object(SPA_TYPE_OBJECT_FORMAT, SPA_PARAM_FORMAT, |o| {
            o.prop_id(SPA_FORMAT_MEDIA_TYPE, SPA_MEDIA_TYPE_VIDEO);
            o.prop_id(SPA_FORMAT_MEDIA_SUBTYPE, SPA_MEDIA_SUBTYPE_RAW);
            o.prop_id(SPA_FORMAT_VIDEO_FORMAT, SPA_VIDEO_FORMAT_RGBA);
            o.push_u32(SPA_FORMAT_VIDEO_SIZE);
            o.push_u32(0);
            o.push_u32(8);
            o.push_u32(SPA_TYPE_RECTANGLE);
            o.push_u32(2560);
            o.push_u32(1440);
            o.pad8();
        });
        let plain_words = b.into_aligned_words();
        let plain_bytes: Vec<u8> = plain_words.iter().flat_map(|w| w.to_ne_bytes()).collect();
        assert_eq!(
            parse_video_format_pod(&plain_bytes),
            Some((VideoFormat::Rgba, 2560, 1440))
        );
    }

    #[test]
    fn frame_cache_tracks_dimensions_and_notifies_redraws() {
        let cache = FrameCache::new();
        assert_eq!(cache.screen_size(), (0.0, 0.0, 1.0));
        assert!(cache.latest(Duration::ZERO).is_none());

        cache.set_logical_size(Some((1920, 1080)));
        assert_eq!(cache.screen_size(), (1920.0, 1080.0, 1.0));

        let (before_count, _) = cache.redraws.now();
        let frame = Frame::new(3840, 2160, vec![0u8; 3840 * 2160 * 4]).unwrap();
        cache.update_frame(frame);

        let (after_count, _) = cache.redraws.now();
        assert!(after_count > before_count);
        assert_eq!(cache.screen_size(), (1920.0, 1080.0, 2.0));
        let got = cache.latest(Duration::ZERO).unwrap();
        assert_eq!((got.width, got.height), (3840, 2160));

        cache.clear();
        assert!(cache.latest(Duration::ZERO).is_none());
        assert_eq!(cache.screen_size(), (0.0, 0.0, 1.0));
        assert_eq!(cache.screen_origin(), (0, 0));
    }

    #[test]
    fn frame_cache_screen_size_handles_integer_fractional_hidpi_and_dynamic_renegotiation() {
        let cache = FrameCache::new();
        cache.set_position((1920, -100));
        assert_eq!(cache.screen_origin(), (1920, -100));

        // 1x scaling
        cache.set_logical_size(Some((1920, 1080)));
        cache.set_stream_size(1920, 1080);
        let (w, h, s) = cache.screen_size();
        assert_eq!((w, h), (1920.0, 1080.0));
        assert!((s - 1.0).abs() < 1e-6);

        // Dynamic PipeWire format renegotiation to 2x HiDPI
        cache.set_stream_size(3840, 2160);
        let (w, h, s) = cache.screen_size();
        assert_eq!((w, h), (1920.0, 1080.0));
        assert!((s - 2.0).abs() < 1e-6);

        // 1.25x fractional HiDPI (1080p logical 1536x864, physical 1920x1080)
        cache.set_logical_size(Some((1536, 864)));
        cache.set_stream_size(1920, 1080);
        let (w, h, s) = cache.screen_size();
        assert_eq!((w, h), (1536.0, 864.0));
        assert!((s - 1.25).abs() < 1e-6);

        // 1.5x fractional HiDPI (4K logical 2560x1440, physical 3840x2160)
        cache.set_logical_size(Some((2560, 1440)));
        cache.set_stream_size(3840, 2160);
        let (w, h, s) = cache.screen_size();
        assert_eq!((w, h), (2560.0, 1440.0));
        assert!((s - 1.5).abs() < 1e-6);

        // 1.75x fractional HiDPI (4K logical 2194x1234, physical 3840x2160)
        cache.set_logical_size(Some((2194, 1234)));
        cache.set_stream_size(3840, 2160);
        let (w, h, s) = cache.screen_size();
        assert_eq!((w, h), (2194.0, 1234.0));
        assert!((s - 1.75).abs() < 0.01);

        // Dynamic PipeWire format renegotiation without Portal logical_size
        cache.set_logical_size(None);
        cache.set_stream_size(1920, 1080);
        assert_eq!(cache.screen_size(), (1920.0, 1080.0, 1.0));
        cache.set_stream_size(2560, 1440);
        assert_eq!(cache.screen_size(), (2560.0, 1440.0, 1.0));

        // Zero dimensions are ignored rather than corrupting cached size
        cache.set_stream_size(0, 0);
        assert_eq!(cache.screen_size(), (2560.0, 1440.0, 1.0));
    }

    #[test]
    fn dynamic_pipewire_library_symbols_resolve_when_installed() {
        if std::path::Path::new("/usr/lib/x86_64-linux-gnu/libpipewire-0.3.so.0").exists() {
            assert!(load_pw_api().is_ok());
        }
    }

    #[test]
    fn frame_cache_wait_newer_than_returns_fresh_frame_and_times_out_cleanly() {
        let cache = Arc::new(FrameCache::new());
        assert_eq!(cache.frame_seq(), 0);
        assert!(!cache.has_frame_or_streaming());

        let f1 = Frame::new(2, 2, vec![1u8; 16]).unwrap();
        cache.update_frame(f1);
        let seq1 = cache.frame_seq();
        assert_eq!(seq1, 1);
        assert!(cache.has_frame_or_streaming());

        // No newer frame -> times out cleanly returning None.
        assert!(cache.wait_newer_than(seq1, Duration::from_millis(10)).is_none());

        // Newer frame delivered from another thread wakes wait_newer_than immediately.
        let cache_bg = cache.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            let f2 = Frame::new(2, 2, vec![99u8; 16]).unwrap();
            cache_bg.update_frame(f2);
        });
        let fresh = cache
            .wait_newer_than(seq1, Duration::from_secs(1))
            .expect("should wake with newer frame");
        t.join().unwrap();
        assert_eq!(fresh.pixels[0], 99);
        assert_eq!(cache.frame_seq(), 2);
    }
}
