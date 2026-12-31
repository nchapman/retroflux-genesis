//! A single synchronous frontend for the workspace's exported symbols.
#![allow(
    unsafe_code,
    reason = "drive the libretro C ABI and copy borrowed callback data"
)]

pub mod discs;

use retroflux_libretro_export::sys;
use retroflux_sdk::{AvInfo, Content, StereoSample};
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, CString, c_void},
    mem::MaybeUninit,
    ptr, slice,
};

// SAFETY: these declarations match the pinned export_core! signatures.
unsafe extern "C" {
    fn retro_set_environment(cb: sys::retro_environment_t);
    fn retro_set_input_poll(cb: sys::retro_input_poll_t);
    fn retro_set_input_state(cb: sys::retro_input_state_t);
    fn retro_set_video_refresh(cb: sys::retro_video_refresh_t);
    fn retro_set_audio_sample_batch(cb: sys::retro_audio_sample_batch_t);
    fn retro_init();
    fn retro_load_game(info: *const sys::retro_game_info) -> bool;
    fn retro_get_system_av_info(out: *mut sys::retro_system_av_info);
    fn retro_get_memory_size(id: u32) -> usize;
    fn retro_get_memory_data(id: u32) -> *mut c_void;
    fn retro_serialize_size() -> usize;
    fn retro_serialize(data: *mut c_void, len: usize) -> bool;
    fn retro_unserialize(data: *const c_void, len: usize) -> bool;
    fn retro_run();
    fn retro_set_controller_port_device(port: u32, device: u32);
    fn retro_reset();
    fn retro_unload_game();
    fn retro_deinit();
}

#[derive(Default)]
struct Output {
    sizes: Vec<(u32, u32)>,
    pixels: Vec<u8>,
    audio: Vec<i16>,
}

thread_local! {
    static FILTER: Cell<Option<&'static CStr>> = const { Cell::new(None) };
    static OUTPUT: RefCell<Output> = RefCell::default();
}

pub fn filter(value: Option<&'static CStr>) {
    FILTER.set(value);
}

unsafe extern "C" fn environment(command: u32, data: *mut c_void) -> bool {
    if command == sys::RETRO_ENVIRONMENT_GET_VARIABLE
        && let Some(value) = FILTER.get()
    {
        // SAFETY: the export supplies a writable variable with a live C string key.
        let query = unsafe { &mut *data.cast::<sys::retro_variable>() };
        // SAFETY: the key is NUL-terminated and remains live for this callback.
        if unsafe { CStr::from_ptr(query.key) } == c"retroflux_genesis_audio_filter" {
            query.value = value.as_ptr();
            return true;
        }
    }
    if command == sys::RETRO_ENVIRONMENT_SET_PIXEL_FORMAT {
        // SAFETY: SET_PIXEL_FORMAT supplies one live retro_pixel_format.
        return unsafe { *data.cast::<sys::retro_pixel_format>() }
            == sys::RETRO_PIXEL_FORMAT_RGB565;
    }
    matches!(
        command,
        sys::RETRO_ENVIRONMENT_SET_GEOMETRY
            | sys::RETRO_ENVIRONMENT_SET_SYSTEM_AV_INFO
            | sys::RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME
    )
}

unsafe extern "C" fn poll() {}
unsafe extern "C" fn input(_: u32, _: u32, _: u32, _: u32) -> i16 {
    0
}

unsafe extern "C" fn video(data: *const c_void, width: u32, height: u32, pitch: usize) {
    OUTPUT.with_borrow_mut(|out| {
        out.sizes.push((width, height));
        if !data.is_null() {
            for y in 0..height as usize {
                // SAFETY: this export supplies width live RGB565 pixels per row.
                let row = unsafe {
                    slice::from_raw_parts(data.cast::<u8>().add(y * pitch), width as usize * 2)
                };
                out.pixels.extend_from_slice(row);
            }
        }
    });
}

unsafe extern "C" fn audio(data: *const i16, len: usize) -> usize {
    if len != 0 {
        // SAFETY: the batch contains two interleaved samples per stereo frame.
        let samples = unsafe { slice::from_raw_parts(data, len * 2) };
        OUTPUT.with_borrow_mut(|out| out.audio.extend_from_slice(samples));
    }
    len
}

pub fn init() {
    init_with(environment);
}

fn init_with(environment: unsafe extern "C" fn(u32, *mut c_void) -> bool) {
    // SAFETY: the only test owns the export on this thread from init to deinit.
    // Callbacks are static and do not reenter the core.
    unsafe {
        retro_set_environment(Some(environment));
        retro_set_video_refresh(Some(video));
        retro_set_audio_sample_batch(Some(audio));
        retro_set_input_poll(Some(poll));
        retro_set_input_state(Some(input));
        retro_init();
    }
}

pub fn controller(port: u32, device: u32) {
    // SAFETY: owner-thread call between frames with a loaded machine.
    unsafe { retro_set_controller_port_device(port, device) };
}

pub fn load(content: Content<'_>) {
    let file = match content {
        Content::None => None,
        Content::Bytes(rom) => Some(crate::files::file(rom)),
    };
    let path = file
        .as_ref()
        .map(|file| CString::new(file.path().to_str().unwrap()).unwrap());
    load_path(path.as_deref());
}

fn load_path(path: Option<&CStr>) {
    let game = path.map(|path| sys::retro_game_info {
        path: path.as_ptr(),
        data: ptr::null(),
        size: 0,
        meta: ptr::null(),
    });
    // SAFETY: game and its path remain live until the load returns.
    assert!(unsafe { retro_load_game(game.as_ref().map_or(ptr::null(), ptr::from_ref)) });
}

pub fn check_av(native: AvInfo) {
    let mut out = MaybeUninit::uninit();
    // SAFETY: the export writes a complete AV struct into aligned local storage.
    let av = unsafe {
        retro_get_system_av_info(out.as_mut_ptr());
        out.assume_init()
    };
    assert_eq!(av.geometry.base_width, native.geometry.width);
    assert_eq!(av.geometry.base_height, native.geometry.height);
    assert_eq!(
        av.geometry.aspect_ratio,
        native.geometry.aspect_ratio.unwrap_or_default()
    );
    assert_eq!(av.timing.fps, native.frames_per_second);
    assert_eq!(av.timing.sample_rate, native.sample_rate_hz);
}

pub fn check_frame(size: (u32, u32), pixels: &[u8], samples: &[StereoSample]) {
    // SAFETY: serial owner-thread call with registered callbacks.
    unsafe { retro_run() };
    let out = OUTPUT.take();
    assert_eq!(out.sizes, [size]);
    assert!(out.pixels == pixels, "RGB565 frame differs");
    assert_eq!(out.audio.len(), samples.len() * 2);
    assert!(
        samples.iter().flat_map(|s| [s.left, s.right]).eq(out.audio),
        "stereo samples differ"
    );
}

pub fn capture(size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    // SAFETY: the destination is exclusively writable and disjoint from the core.
    unsafe {
        assert_eq!(retro_serialize_size(), size);
        assert!(retro_serialize(bytes.as_mut_ptr().cast(), size));
    }
    bytes
}

pub fn restore(bytes: &[u8]) -> bool {
    // SAFETY: this immutable state buffer is live for the entire call.
    unsafe { retro_unserialize(bytes.as_ptr().cast(), bytes.len()) }
}

pub fn check_memory(id: u32, native: &[u8]) {
    // SAFETY: query length first, then read the view before any further ABI call.
    unsafe {
        assert_eq!(retro_get_memory_size(id), native.len());
        let data = retro_get_memory_data(id).cast::<u8>();
        if native.is_empty() {
            assert!(data.is_null());
        } else {
            assert!(!data.is_null());
            assert!(
                slice::from_raw_parts(data, native.len()) == native,
                "memory region {id} differs"
            );
        }
    }
}

pub fn restore_save(save: &[u8]) {
    assert!(!save.is_empty());
    // SAFETY: only the owner writes the battery, between calls, within its
    // reported length and from a separate host allocation.
    unsafe {
        let id = sys::RETRO_MEMORY_SAVE_RAM;
        assert_eq!(retro_get_memory_size(id), save.len());
        let data = retro_get_memory_data(id).cast::<u8>();
        assert!(!data.is_null());
        ptr::copy_nonoverlapping(save.as_ptr(), data, save.len());
    }
}

pub fn reset() {
    // SAFETY: serial owner-thread call with content loaded.
    unsafe { retro_reset() };
}

pub fn unload() {
    // SAFETY: all frontend views have expired before unload.
    unsafe { retro_unload_game() };
}

pub fn deinit() {
    // SAFETY: last call on the owner thread, after unloading.
    unsafe { retro_deinit() };
}
