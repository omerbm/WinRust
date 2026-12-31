//! Copied images in memory: packed without loss, with a small picture for the panel (a 2560x1600 one is 16 MB raw).

use super::*;
use super::layout::fit_image;
use super::store::dib_pixel_offset;
use windows_sys::Win32::Storage::Compression::COMPRESS_ALGORITHM_XPRESS_HUFF;

/// The cabinet compression entry points are Windows 8+: resolved at run time. Where they do not
/// exist (Windows 7) packing simply never shrinks and packed history comes back as None.
mod cabinet {
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

    pub(super) type CreateFn = unsafe extern "system" fn(i32, *const c_void, *mut *mut c_void) -> i32;
    pub(super) type XferFn = unsafe extern "system" fn(*mut c_void, *const c_void, usize, *mut c_void, u32, *mut u32) -> i32;
    pub(super) type CloseFn = unsafe extern "system" fn(*mut c_void);

    pub(super) struct Api {
        pub create_c: Option<CreateFn>,
        pub compress: Option<XferFn>,
        pub close_c: Option<CloseFn>,
        pub create_d: Option<CreateFn>,
        pub decompress: Option<XferFn>,
        pub close_d: Option<CloseFn>,
    }

    pub(super) fn api() -> &'static Api {
        static API: OnceLock<Api> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let get = |lib: windows_sys::Win32::Foundation::HMODULE, name: &[u8]| GetProcAddress(lib, name.as_ptr()).map(|f| f as usize).unwrap_or(0);
            let name: Vec<u16> = "cabinet.dll".encode_utf16().chain([0]).collect();
            let lib = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            let at = |n: &[u8]| {
                let a = get(lib, n);
                (a != 0).then(|| unsafe { std::mem::transmute::<usize, CreateFn>(a) })
            };
            let atx = |n: &[u8]| {
                let a = get(lib, n);
                (a != 0).then(|| unsafe { std::mem::transmute::<usize, XferFn>(a) })
            };
            let atc = |n: &[u8]| {
                let a = get(lib, n);
                (a != 0).then(|| unsafe { std::mem::transmute::<usize, CloseFn>(a) })
            };
            Api {
                create_c: at(b"CreateCompressor\0"),
                compress: atx(b"Compress\0"),
                close_c: atc(b"CloseCompressor\0"),
                create_d: at(b"CreateDecompressor\0"),
                decompress: atx(b"Decompress\0"),
                close_d: atc(b"CloseDecompressor\0"),
            }
        })
    }
}

// The picture for the panel: three times the card's space in logical pixels, enough for a 300% screen.
const THUMB_W: i32 = PANEL_W * 2;
const THUMB_H: i32 = (IMG_CARD_H - 34) * 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packed {
    bytes: Vec<u8>, // as long as `len`: they did not get smaller, and are only split
    len: usize,
    step: usize, // bytes in a pixel
}

impl Packed {
    /// Takes some 100 ms for a whole screen: not on the bar's thread.
    pub(super) fn new(dib: Vec<u8>) -> Self {
        let (len, step) = (dib.len(), if dib.get(14) == Some(&24) { 3 } else { 4 });
        let flat = split(&dib, step);
        drop(dib);
        Self { bytes: unsafe { compress(&flat) }.unwrap_or(flat), len, step }
    }

    pub(super) fn size(&self) -> usize {
        self.bytes.len()
    }

    pub(super) fn unpack(&self) -> Option<Vec<u8>> {
        if self.bytes.len() == self.len {
            return Some(join(&self.bytes, self.step));
        }
        Some(join(&unsafe { decompress(&self.bytes, self.len) }?, self.step))
    }
}

/// Each colour on its own, as the difference to the pixel before: a third smaller when packed than the pixels as they are.
fn split(b: &[u8], step: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    for c in 0..step {
        let mut prev = 0;
        for &v in b.iter().skip(c).step_by(step) {
            out.push(v.wrapping_sub(prev));
            prev = v;
        }
    }
    out
}

fn join(flat: &[u8], step: usize) -> Vec<u8> {
    let mut out = vec![0; flat.len()];
    let mut from = flat.iter();
    for c in 0..step {
        let mut prev = 0u8;
        for (o, d) in out.iter_mut().skip(c).step_by(step).zip(&mut from) {
            prev = prev.wrapping_add(*d);
            *o = prev;
        }
    }
    out
}

/// None when it does not get smaller.
unsafe fn compress(b: &[u8]) -> Option<Vec<u8>> {
    let api = cabinet::api();
    let (create, xfer, close) = (api.create_c?, api.compress?, api.close_c?);
    let mut c = null_mut();
    if create(COMPRESS_ALGORITHM_XPRESS_HUFF as i32, null(), &mut c) == 0 {
        return None;
    }
    let (mut out, mut n) = (vec![0u8; b.len()], 0);
    let ok = xfer(c, b.as_ptr().cast(), b.len(), out.as_mut_ptr().cast(), out.len() as u32, &mut n) != 0;
    close(c);
    (ok && (n as usize) < b.len()).then(|| out[..n as usize].to_vec())
}

unsafe fn decompress(b: &[u8], len: usize) -> Option<Vec<u8>> {
    let api = cabinet::api();
    let (create, xfer, close) = (api.create_d?, api.decompress?, api.close_d?);
    let mut d = null_mut();
    if create(COMPRESS_ALGORITHM_XPRESS_HUFF as i32, null(), &mut d) == 0 {
        return None;
    }
    let (mut out, mut n) = (vec![0u8; len], 0);
    let ok = xfer(d, b.as_ptr().cast(), b.len(), out.as_mut_ptr().cast(), len as u32, &mut n) != 0;
    close(d);
    (ok && n as usize == len).then_some(out)
}

/// A small DIB of `dib` (`w` x `h`) for the panel; empty when Windows refuses the bitmap.
pub(super) unsafe fn thumbnail(dib: &[u8], w: i32, h: i32) -> Vec<u8> {
    let (tw, th) = fit_image(w, h, THUMB_W, THUMB_H);
    let dc = CreateCompatibleDC(null_mut());
    let (bmp, bits) = crate::back_buffer(dc, tw, th, true);
    let mut out = vec![];
    if !bits.is_null() {
        let old = SelectObject(dc, bmp);
        stretch(dc, dib, w, h, RECT { left: 0, top: 0, right: tw, bottom: th });
        GdiFlush();
        let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: tw, biHeight: -th, biPlanes: 1, biBitCount: 32, ..zeroed() };
        out.extend_from_slice(std::slice::from_raw_parts((&raw const head).cast(), size_of::<BITMAPINFOHEADER>()));
        out.extend_from_slice(std::slice::from_raw_parts(bits.cast(), (tw * th * 4) as usize));
        SelectObject(dc, old);
    }
    if !bmp.is_null() {
        DeleteObject(bmp);
    }
    DeleteDC(dc);
    out
}

/// Draws `dib` (`w` x `h`) smoothly scaled over `to`.
pub(super) unsafe fn stretch(dc: HDC, dib: &[u8], w: i32, h: i32, to: RECT) {
    let Some(px_off) = dib_pixel_offset(dib) else { return };
    SetStretchBltMode(dc, HALFTONE);
    SetBrushOrgEx(dc, 0, 0, null_mut());
    StretchDIBits(dc, to.left, to.top, to.right - to.left, to.bottom - to.top, 0, 0, w, h, dib.as_ptr().add(px_off).cast(), dib.as_ptr().cast(), DIB_RGB_COLORS, SRCCOPY);
}
