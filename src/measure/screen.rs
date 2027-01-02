//! The last pictures of the first screen and when each was shown, from Windows' own desktop duplication (DXGI). Its
//! interfaces are plain tables of functions, called here by their place in the table.
use crate::measure::system::{Handle, Rect};
use std::collections::VecDeque;
use std::ffi::{c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

#[repr(C)]
struct Id(u32, u16, u16, [u8; 8]);
const DXGI_DEVICE: Id = Id(0x54ec77fa, 0x1377, 0x44e6, [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c]);
const DXGI_OUTPUT1: Id = Id(0x00cddea8, 0x939b, 0x4b83, [0xa3, 0x40, 0xa6, 0x85, 0x22, 0x66, 0x66, 0xcc]);

const D3D11_TEXTURE: Id = Id(0x6f15aaf2, 0xd208, 0x4e89, [0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c]);

#[repr(C)]
#[derive(Default)]
struct Texture { width: u32, height: u32, mips: u32, count: u32, format: u32, samples: [u32; 2], usage: u32, bind: u32, access: u32, more: u32 }
#[repr(C)]
struct Mapped { bytes: *const u8, row: u32, depth: u32 }
#[repr(C)]
#[derive(Default)]
struct Frame { shown: i64, mouse: i64, rest: [u32; 8] }

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn LoadLibraryA(name: *const c_char) -> Handle;
    fn GetProcAddress(library: Handle, name: *const c_char) -> Handle;
    fn QueryPerformanceCounter(ticks: *mut i64) -> i32;
    fn QueryPerformanceFrequency(ticks: *mut i64) -> i32;
}

/// An interface, released with this value.
struct Com(Handle);
impl Drop for Com { fn drop(&mut self) { unsafe { self.at::<extern "system" fn(Handle) -> u32>(2)(self.0); } } }
impl Com {
    /// The function at a place in the table. `F` must be its type.
    unsafe fn at<F>(&self, place: usize) -> F { unsafe { (*self.0.cast::<*const F>()).add(place).read() } }

    fn made(make: impl FnOnce(*mut Handle) -> i32) -> Option<Com> {
        let mut made = null_mut();
        (make(&mut made) >= 0 && !made.is_null()).then_some(Com(made))
    }

    fn as_a(&self, id: &Id) -> Option<Com> { Com::made(|m| unsafe { self.at::<extern "system" fn(Handle, *const Id, *mut Handle) -> i32>(0)(self.0, id, m) }) }
}

struct Screen { device: Com, context: Com, duplication: Com }

fn duplicate() -> Option<Screen> {
    const HARDWARE: u32 = 1;
    const SDK: u32 = 7;
    type Create = extern "system" fn(Handle, u32, Handle, u32, Handle, u32, u32, *mut Handle, Handle, *mut Handle) -> i32;
    type Make = extern "system" fn(Handle, *mut Handle) -> i32;
    type Pick = extern "system" fn(Handle, u32, *mut Handle) -> i32;
    type Duplicate = extern "system" fn(Handle, Handle, *mut Handle) -> i32;
    let mut context = null_mut();
    // Loaded only here, so that a check without a window doesn't wait for it.
    let create = unsafe { GetProcAddress(LoadLibraryA(c"d3d11.dll".as_ptr()), c"D3D11CreateDevice".as_ptr()) };
    if create.is_null() { return None; }
    let create = unsafe { std::mem::transmute::<Handle, Create>(create) };
    let device = Com::made(|m| create(null_mut(), HARDWARE, null_mut(), 0, null_mut(), 0, SDK, m, null_mut(), &mut context))?;
    let context = Com(context);
    let dxgi = device.as_a(&DXGI_DEVICE)?;
    let adapter = Com::made(|m| unsafe { dxgi.at::<Make>(7)(dxgi.0, m) })?;
    let output = Com::made(|m| unsafe { adapter.at::<Pick>(7)(adapter.0, 0, m) })?.as_a(&DXGI_OUTPUT1)?;
    let duplication = Com::made(|m| unsafe { output.at::<Duplicate>(22)(output.0, device.0, m) })?;
    Some(Screen { device, context, duplication })
}

/// Every second pixel of every second row: enough to tell pictures apart.
const STEP: usize = 2;
/// Of a color without the fourth byte, which has no meaning on a screen.
pub const COLOR: u32 = 0xff_ffff;
pub struct Picture { pub width: usize, pub pixels: Vec<u32> }

/// Each with the time it was shown.
static PICTURES: Mutex<VecDeque<(Instant, Picture)>> = Mutex::new(VecDeque::new());
const KEPT: usize = 16;

/// Follows the screen from the first call on.
pub fn follow() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| { std::thread::spawn(|| loop {
        if let Some(screen) = duplicate() { screen.read(); }
        std::thread::sleep(Duration::from_secs(1)); // it can be refused for a while, and asking costs the app time
    }); });
}

impl Screen {
    /// Until Windows takes the duplication back, as it does when the screen changes its size.
    fn read(&self) -> Option<()> {
        const NOTHING_NEW: i32 = 0x887a_0027_u32 as i32;
        type Next = extern "system" fn(Handle, u32, *mut Frame, *mut Handle) -> i32;
        type Done = extern "system" fn(Handle) -> i32;
        let d = &self.duplication;
        let (next, done) = unsafe { (d.at::<Next>(8), d.at::<Done>(14)) };
        let (mut ticks, mut copy) = (0, None);
        unsafe { QueryPerformanceFrequency(&mut ticks); }
        loop {
            let (mut frame, mut picture) = (Frame::default(), null_mut());
            let got = next(d.0, 1000, &mut frame, &mut picture);
            if got == NOTHING_NEW { continue; }
            if got < 0 { return None; }
            let picture = Com(picture);
            if frame.shown != 0 {
                let mut now = 0;
                unsafe { QueryPerformanceCounter(&mut now); }
                let shown = Instant::now() - Duration::from_secs_f64((now - frame.shown).max(0) as f64 / ticks as f64);
                let picture = self.pixels(&picture.as_a(&D3D11_TEXTURE)?, &mut copy)?;
                let mut kept = PICTURES.lock().unwrap();
                if kept.len() == KEPT { kept.pop_front(); }
                kept.push_back((shown, picture));
            }
            drop(picture);
            done(d.0);
        }
    }

    /// The graphics card's picture, by way of a copy that the processor can read.
    fn pixels(&self, picture: &Com, copy: &mut Option<(Com, Texture)>) -> Option<Picture> {
        type Describe = extern "system" fn(Handle, *mut Texture);
        type Create = extern "system" fn(Handle, *const Texture, *const c_void, *mut Handle) -> i32;
        type Copy = extern "system" fn(Handle, Handle, Handle);
        type Map = extern "system" fn(Handle, Handle, u32, u32, u32, *mut Mapped) -> i32;
        type Unmap = extern "system" fn(Handle, Handle, u32);
        const READABLE: u32 = 0x2_0000;
        const STAGING: u32 = 3;
        const READ: u32 = 1;
        if copy.is_none() {
            let mut kind = Texture::default();
            unsafe { picture.at::<Describe>(10)(picture.0, &mut kind); }
            kind = Texture { usage: STAGING, bind: 0, access: READABLE, more: 0, ..kind };
            *copy = Some((Com::made(|m| unsafe { self.device.at::<Create>(5)(self.device.0, &kind, null(), m) })?, kind));
        }
        let (copy, kind) = copy.as_ref()?;
        let (c, mut map) = (&self.context, Mapped { bytes: null(), row: 0, depth: 0 });
        unsafe {
            c.at::<Copy>(47)(c.0, copy.0, picture.0);
            if c.at::<Map>(14)(c.0, copy.0, 0, READ, 0, &mut map) < 0 { return None; }
            let row = |y: usize| std::slice::from_raw_parts(map.bytes.add(y * map.row as usize).cast::<u32>(), kind.width as usize);
            let pixels = (0..kind.height as usize).step_by(STEP).flat_map(|y| row(y).iter().step_by(STEP).map(|p| p & COLOR)).collect();
            c.at::<Unmap>(15)(c.0, copy.0, 0);
            Some(Picture { width: (kind.width as usize).div_ceil(STEP), pixels })
        }
    }
}

/// Since when the screen has shown `seen` at `place`, if it does, looking back no further than `from`. Nine tenths must be
/// the same, so that a blinking cursor or a clock doesn't matter, and also nine tenths of what stands out from its most
/// common color, so that a few words on an empty page do.
pub fn shown_since(place: &Rect, seen: &Picture, from: Instant) -> Option<Instant> {
    let size = [place.right - place.left, place.bottom - place.top].map(|n| n as usize);
    if size != [seen.width, seen.pixels.len() / seen.width] { return None; } // Windows stretches it
    let kept = PICTURES.lock().unwrap();
    let last = &kept.back()?.1;
    let (width, height) = (last.width, last.pixels.len() / last.width);
    // The place of a pixel in a picture of the screen, and its color.
    let all: Vec<(usize, u32)> = (0..width * height).filter_map(|i| {
        let [x, y] = [(i % width, place.left), (i / width, place.top)].map(|(n, start)| usize::try_from((n * STEP) as i32 - start).ok());
        let (x, y) = (x.filter(|x| *x < size[0])?, y.filter(|y| *y < size[1])?);
        Some((i, seen.pixels[y * seen.width + x]))
    }).collect();
    let mut colors: Vec<u32> = all.iter().map(|p| p.1).collect();
    colors.sort_unstable();
    let ground = colors.chunk_by(|a, b| a == b).max_by_key(|c| c.len())?[0];
    let content: Vec<(usize, u32)> = all.iter().copied().filter(|p| p.1 != ground).collect();
    if content.is_empty() { return None; }
    let most = |p: &Picture, of: &[(usize, u32)]| of.iter().filter(|(i, color)| p.pixels[*i] == *color).count() * 10 >= of.len() * 9;
    let same = |p: &&(Instant, Picture)| p.1.pixels.len() == last.pixels.len() && most(&p.1, &content) && most(&p.1, &all);
    let back = kept.iter().rev().take_while(|p| p.0 >= from).skip_while(|p| !same(p));
    back.take_while(same).last().map(|p| p.0)
}

const _: () = assert!(size_of::<Frame>() == 48);
