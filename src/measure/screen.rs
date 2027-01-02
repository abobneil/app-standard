//! The last pictures of the first screen and when each was shown, from Windows' own desktop duplication (DXGI). Its
//! interfaces are plain tables of functions, called here by their place in the table.
use crate::measure::system::{Handle, Rect};
use std::collections::VecDeque;
use std::ffi::c_void;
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

#[link(name = "d3d11", kind = "raw-dylib")]
unsafe extern "system" {
    fn D3D11CreateDevice(adapter: Handle, kind: u32, software: Handle, flags: u32, levels: Handle, count: u32, sdk: u32, device: *mut Handle, level: Handle, context: *mut Handle) -> i32;
}
#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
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
    type Make = extern "system" fn(Handle, *mut Handle) -> i32;
    type Pick = extern "system" fn(Handle, u32, *mut Handle) -> i32;
    type Duplicate = extern "system" fn(Handle, Handle, *mut Handle) -> i32;
    let mut context = null_mut();
    let device = Com::made(|m| unsafe { D3D11CreateDevice(null_mut(), HARDWARE, null_mut(), 0, null_mut(), 0, SDK, m, null_mut(), &mut context) })?;
    let context = Com(context);
    let dxgi = device.as_a(&DXGI_DEVICE)?;
    let adapter = Com::made(|m| unsafe { dxgi.at::<Make>(7)(dxgi.0, m) })?;
    let output = Com::made(|m| unsafe { adapter.at::<Pick>(7)(adapter.0, 0, m) })?.as_a(&DXGI_OUTPUT1)?;
    let duplication = Com::made(|m| unsafe { output.at::<Duplicate>(22)(output.0, device.0, m) })?;
    Some(Screen { device, context, duplication })
}

/// Every second pixel of every second row: enough to tell pictures apart.
const STEP: usize = 2;
struct Picture { shown: Instant, width: usize, pixels: Vec<u32> }

static PICTURES: Mutex<VecDeque<Picture>> = Mutex::new(VecDeque::new());
const KEPT: usize = 16;

/// Follows the screen from the first call on.
pub fn follow() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| { std::thread::spawn(|| while let Some(screen) = duplicate() { screen.read(); }); });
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
                let (width, pixels) = self.pixels(&picture.as_a(&D3D11_TEXTURE)?, &mut copy)?;
                let mut kept = PICTURES.lock().unwrap();
                if kept.len() == KEPT { kept.pop_front(); }
                kept.push_back(Picture { shown, width, pixels });
            }
            drop(picture);
            done(d.0);
        }
    }

    /// The graphics card's picture, by way of a copy that the processor can read.
    fn pixels(&self, picture: &Com, copy: &mut Option<(Com, Texture)>) -> Option<(usize, Vec<u32>)> {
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
            let pixels = (0..kind.height as usize).step_by(STEP).flat_map(|y| row(y).iter().step_by(STEP).copied()).collect();
            c.at::<Unmap>(15)(c.0, copy.0, 0);
            Some(((kind.width as usize).div_ceil(STEP), pixels))
        }
    }
}

/// Since when `place` has looked as it did at `until`, seen from `from` on. Nine tenths of it must be
/// the same, so that a blinking cursor or a clock doesn't matter, and also nine tenths of what stands out from its most
/// common color, so that a few words on an empty page do.
pub fn same_since(place: &Rect, from: Instant, until: Instant) -> Option<Instant> {
    let kept = PICTURES.lock().unwrap();
    let mut back = kept.iter().rev().skip_while(|p| p.shown > until).take_while(|p| p.shown >= from);
    let last = back.next()?;
    let (height, step) = (last.pixels.len() / last.width, STEP as i32);
    let side = |a: i32, most: usize| (a.max(0) / step) as usize..most;
    let inside = |p: &usize| ((p % last.width) as i32) < place.right / step && ((p / last.width) as i32) < place.bottom / step;
    let all: Vec<usize> = side(place.top, height).flat_map(|y| side(place.left, last.width).map(move |x| y * last.width + x)).filter(inside).collect();
    let mut colors: Vec<u32> = all.iter().map(|p| last.pixels[*p]).collect();
    colors.sort_unstable();
    let ground = colors.chunk_by(|a, b| a == b).max_by_key(|c| c.len())?[0];
    let content: Vec<usize> = all.iter().copied().filter(|p| last.pixels[*p] != ground).collect();
    if content.is_empty() { return None; }
    let most = |p: &Picture, of: &[usize]| of.iter().filter(|i| p.pixels[**i] == last.pixels[**i]).count() * 10 >= of.len() * 9;
    let same = |p: &&Picture| p.pixels.len() == last.pixels.len() && most(p, &content) && most(p, &all);
    Some(back.take_while(same).last().unwrap_or(last).shown)
}

const _: () = assert!(size_of::<Frame>() == 48);
