//! Screenshots and clips of the running game. They are made by a process of their own (`--shot`, `--clip`),
//! which the recorder by the clock starts when a key is pressed, so nothing of this costs anything before that.
//! A clip is packed once, by the graphics chip where there is one. The packed pictures stay in memory;
//! a recording writes them to the disk as they come, and the last seconds are written when asked for.
use crate::config::{Clips, Settings};
use crate::util::{diary, safe_name, stamp};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::{Common::*, IDXGIDevice}};
use windows::Win32::Media::{Audio::*, MediaFoundation::*};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::{Com::*, WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop}};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindow};
use windows::core::*;

/// All times here are in steps of 100 ns on the clock that pictures and sound both come with.
const SEC: i64 = 10_000_000;
const RATE: i64 = 48_000;
fn clock() -> i64 {
    let (mut a, mut f) = (0, 1);
    unsafe { let _ = QueryPerformanceCounter(&mut a); let _ = QueryPerformanceFrequency(&mut f); }
    (a as i128 * SEC as i128 / f as i128) as i64
}

/// "Ctrl+Shift+F9" as Windows wants it: what is held down, and the key.
pub fn key(t: &str) -> Option<(u32, u32)> {
    let mut held = 0;
    let mut k = None;
    for p in t.split('+').map(str::trim) {
        match p {
            "Alt" => held |= 1,
            "Ctrl" => held |= 2,
            "Shift" => held |= 4,
            _ if k.is_some() => return None,
            "Insert" => k = Some(0x2D),
            "Home" => k = Some(0x24),
            "End" => k = Some(0x23),
            "PageUp" => k = Some(0x21),
            "PageDown" => k = Some(0x22),
            _ => k = Some(match p.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
                Some(n @ 1..=12) => 0x6F + n,
                _ => p.bytes().next().filter(|c| p.len() == 1 && (c.is_ascii_uppercase() || c.is_ascii_digit()))? as u32,
            }),
        }
    }
    // A bare letter would be swallowed while typing in the game.
    k.filter(|k| held & 3 != 0 || (0x70..=0x7B).contains(k) || matches!(k, 0x2D | 0x21..=0x24)).map(|k| (held, k))
}

/// Where the pictures and clips of a game go. Hidden games share one folder that doesn't name them.
pub fn folder(c: &Clips, game: &str, hidden: bool) -> PathBuf {
    base(c).join(if hidden { "Other".into() } else { safe_name(game) })
}
pub fn base(c: &Clips) -> PathBuf {
    if !c.dir.trim().is_empty() { return c.dir.trim().into() }
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Videos").join("GameHub")
}
/// A name that is still free: "2027-01-01 21-05-17 clip.mp4". The gallery reads the kind from it.
fn fresh(dir: &Path, kind: &str) -> std::result::Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let s = stamp();
    Ok((1..).map(|i| dir.join(if i == 1 { format!("{s}{kind}") } else { format!("{s} ({i}){kind}") })).find(|p| !p.exists()).unwrap())
}

/// Short tones, because a game in full screen covers every message: (pitch, milliseconds).
fn tone(t: &[(f32, u32)]) {
    // Read each time, because this runs in other processes than the window. The window's switch for sounds
    // doesn't count here: these tones are the only sign that a key worked.
    let g = crate::sound::gain(true, Settings::load().volume);
    if g <= 0.0 { return }
    let mut d: Vec<u8> = vec![];
    for (hz, ms) in t {
        let n = 22050 * ms / 1000;
        for i in 0..n {
            let a = (i.min(n - i) as f32 / 200.0).min(1.0) * 20000.0 * g;
            d.extend(((i as f32 / 22050.0 * hz * std::f32::consts::TAU).sin() * a).to_le_bytes_i16());
        }
    }
    let mut w = b"RIFF".to_vec();
    w.extend((36 + d.len() as u32).to_le_bytes());
    w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    w.extend(22050u32.to_le_bytes());
    w.extend(44100u32.to_le_bytes());
    w.extend(b"\x02\0\x10\0data");
    w.extend((d.len() as u32).to_le_bytes());
    w.extend(d);
    unsafe { let _ = PlaySoundW(PCWSTR(w.as_ptr().cast()), None, SND_MEMORY | SND_SYNC | SND_NODEFAULT); }
}
trait Short { fn to_le_bytes_i16(self) -> [u8; 2]; }
impl Short for f32 { fn to_le_bytes_i16(self) -> [u8; 2] { (self as i16).to_le_bytes() } }
const SNAP: &[(f32, u32)] = &[(1400.0, 35), (1900.0, 45)];
const START: &[(f32, u32)] = &[(700.0, 90), (1050.0, 110)];
const STOP: &[(f32, u32)] = &[(1050.0, 90), (700.0, 110)];
const KEPT: &[(f32, u32)] = &[(1050.0, 70), (1400.0, 70), (1750.0, 90)];
const NO: &[(f32, u32)] = &[(260.0, 160), (200.0, 220)];

/// The key for the last seconds was pressed, but nothing is kept.
pub fn refuse() { std::thread::spawn(|| tone(NO)); }

/// The window's pictures, straight from Windows.
struct Look { d: ID3D11Device, c: ID3D11DeviceContext, pool: Direct3D11CaptureFramePool, ses: GraphicsCaptureSession, size: SizeInt32, hwnd: HWND }
impl Look {
    unsafe fn new(hwnd: HWND, video: bool) -> Result<Look> { unsafe {
        let (mut d, mut c) = (None, None);
        let fl = D3D11_CREATE_DEVICE_BGRA_SUPPORT | if video { D3D11_CREATE_DEVICE_VIDEO_SUPPORT } else { D3D11_CREATE_DEVICE_FLAG(0) };
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), fl, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c))
            .or_else(|_| D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)))?;
        let (d, c): (ID3D11Device, ID3D11DeviceContext) = (d.unwrap(), c.unwrap());
        let _ = d.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let item: GraphicsCaptureItem = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(hwnd)?;
        let rd: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&d.cast::<IDXGIDevice>()?)?.cast()?;
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&rd, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
        let ses = pool.CreateCaptureSession(&item)?;
        // Older versions of Windows always draw their yellow border.
        let _ = ses.SetIsBorderRequired(false);
        let _ = ses.SetIsCursorCaptureEnabled(video);
        Ok(Look { d, c, pool, ses, size, hwnd })
    } }
    /// The game itself without the title bar and frame, in picture coordinates.
    fn inside(&self) -> D3D11_BOX {
        let (w, h) = (self.size.Width.max(2), self.size.Height.max(2));
        let (mut f, mut c, mut p) = (RECT::default(), RECT::default(), POINT::default());
        let ok = unsafe {
            DwmGetWindowAttribute(self.hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut f).cast(), size_of::<RECT>() as u32).is_ok()
                && GetClientRect(self.hwnd, &mut c).is_ok() && ClientToScreen(self.hwnd, &mut p).as_bool()
        };
        let (x, y) = if ok { ((p.x - f.left).clamp(0, w - 2), (p.y - f.top).clamp(0, h - 2)) } else { (0, 0) };
        let (cw, ch) = if ok && c.right > 1 && c.bottom > 1 { (c.right.min(w - x), c.bottom.min(h - y)) } else { (w - x, h - y) };
        D3D11_BOX { left: x as u32, top: y as u32, front: 0, right: (x + cw) as u32, bottom: (y + ch) as u32, back: 1 }
    }
}
impl Drop for Look {
    fn drop(&mut self) { let _ = self.ses.Close(); let _ = self.pool.Close(); }
}
fn texture(f: &Direct3D11CaptureFrame) -> Result<ID3D11Texture2D> { unsafe { f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface() } }
fn plain(w: u32, h: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, ..Default::default() }
}

/// One picture of the window as red, green, blue.
unsafe fn snap(hwnd: HWND) -> Result<image::RgbImage> { unsafe {
    let l = Look::new(hwnd, false)?;
    let (tx, rx) = sync_channel::<()>(1);
    l.pool.FrameArrived(&TypedEventHandler::new(move |_, _| { let _ = tx.try_send(()); Ok(()) }))?;
    l.ses.StartCapture()?;
    let t = Instant::now();
    let f = loop {
        let _ = rx.recv_timeout(Duration::from_millis(100));
        if let Ok(f) = l.pool.TryGetNextFrame() { break f }
        if t.elapsed() > Duration::from_secs(3) { return Err(Error::new(HRESULT(0x80004005u32 as i32), "the window gave no picture")) }
    };
    let b = l.inside();
    let (w, h) = (b.right - b.left, b.bottom - b.top);
    let mut tex = None;
    l.d.CreateTexture2D(&D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..plain(w, h) }, None, Some(&mut tex))?;
    let tex = tex.unwrap();
    l.c.CopySubresourceRegion(&tex, 0, 0, 0, 0, &texture(&f)?, 0, Some(&b));
    let _ = f.Close();
    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
    l.c.Map(&tex, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
    let mut v = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h as usize {
        let row = std::slice::from_raw_parts(m.pData.cast::<u8>().add(y * m.RowPitch as usize), w as usize * 4);
        v.extend(row.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]));
    }
    l.c.Unmap(&tex, 0);
    Ok(image::RgbImage::from_raw(w, h, v).unwrap())
} }
/// `--shot WINDOW FOLDER`
pub fn shot(hwnd: &str, dir: &str) {
    let h = HWND(hwnd.parse::<isize>().unwrap_or(0) as _);
    let r = unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); snap(h) }.map_err(|e| e.to_string())
        .and_then(|i| { let p = fresh(Path::new(dir), ".png")?; i.save(&p).map_err(|e| e.to_string())?; Ok(p) });
    match r {
        Ok(p) => { diary(&format!("screenshot: {}", p.display())); tone(SNAP) }
        Err(e) => { diary(&format!("PROBLEM: screenshot: {e}")); tone(NO) }
    }
}

/// One packed picture. `n` counts them.
#[derive(Clone)]
struct Piece { n: u64, at: i64, key: bool, data: Arc<[u8]> }
#[derive(Default)]
struct Ring { v: VecDeque<Piece>, head: Vec<u8>, count: u64, last: i64, mixed: bool }
/// A stretch of sound: when it began, and 16-bit stereo.
type Chunk = (i64, Arc<[u8]>);
type Sound = Arc<Mutex<VecDeque<Chunk>>>;

/// The parts of a packed picture: where each begins and its kind.
fn nals(d: &[u8]) -> Vec<(usize, u8)> {
    let (mut o, mut i) = (vec![], 0);
    while i + 3 < d.len() { if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 { o.push((i, d[i + 3] & 31)); i += 3 } else { i += 1 } }
    o
}
impl Ring {
    fn add(&mut self, at: i64, data: &[u8], keep: i64) {
        let k = nals(data);
        let key = k.iter().any(|x| x.1 == 5);
        if key && self.head.is_empty() {
            if let Some(i) = k.iter().position(|x| x.1 == 7) {
                let end = k[i..].iter().find(|x| !matches!(x.1, 7 | 8)).map_or(data.len(), |x| x.0);
                self.head = data[k[i].0..end].to_vec();
            }
        }
        self.mixed |= self.v.back().is_some_and(|p| p.at >= at);
        self.v.push_back(Piece { n: self.count, at, key, data: data.into() });
        self.count += 1;
        self.last = clock();
        // Whole groups leave together, so the first one always starts with a full picture.
        while let Some(j) = self.v.iter().skip(1).position(|p| p.key).map(|j| j + 1) { if self.v[j].at < at - keep { self.v.drain(..j); } else { break } }
    }
}
#[implement(IMFSampleGrabberSinkCallback)]
struct Grab { ring: Arc<Mutex<Ring>>, keep: i64 }
impl IMFClockStateSink_Impl for Grab_Impl {
    fn OnClockStart(&self, _: i64, _: i64) -> Result<()> { Ok(()) }
    fn OnClockStop(&self, _: i64) -> Result<()> { Ok(()) }
    fn OnClockPause(&self, _: i64) -> Result<()> { Ok(()) }
    fn OnClockRestart(&self, _: i64) -> Result<()> { Ok(()) }
    fn OnClockSetRate(&self, _: i64, _: f32) -> Result<()> { Ok(()) }
}
impl IMFSampleGrabberSinkCallback_Impl for Grab_Impl {
    fn OnSetPresentationClock(&self, _: Ref<IMFPresentationClock>) -> Result<()> { Ok(()) }
    fn OnProcessSample(&self, _: *const GUID, _: u32, at: i64, _: i64, b: *const u8, n: u32) -> Result<()> {
        // Nobody may hold this lock for long: Windows finishes files on the same few threads that wait here.
        self.ring.lock().unwrap().add(at, unsafe { std::slice::from_raw_parts(b, n as usize) }, self.keep);
        Ok(())
    }
    fn OnShutdown(&self) -> Result<()> { Ok(()) }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Form { w: u32, h: u32, fps: u32, mbit: u32 }
/// The clip's size: never larger than the game, same shape, even numbers.
fn form(w: u32, h: u32, c: &Clips) -> Form {
    let k = if c.height == 0 { 1.0 } else { (c.height as f64 / h as f64).min(1.0) };
    // H.264 on common chips ends at 4096.
    let k = k.min(4096.0 / w as f64);
    let e = |v: u32| ((v as f64 * k / 2.0).round() as u32 * 2).max(64);
    Form { w: e(w), h: e(h), fps: c.fps.clamp(10, 120), mbit: c.mbit.clamp(1, 100) }
}
fn pair(a: u32, b: u32) -> u64 { (a as u64) << 32 | b as u64 }
fn video(sub: &GUID, w: u32, h: u32, f: &Form) -> Result<IMFMediaType> { unsafe {
    let t = MFCreateMediaType()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    t.SetGUID(&MF_MT_SUBTYPE, sub)?;
    t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
    t.SetUINT64(&MF_MT_FRAME_RATE, pair(f.fps, 1))?;
    t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
    t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    if *sub == MFVideoFormat_H264 { t.SetUINT32(&MF_MT_AVG_BITRATE, f.mbit * 1_000_000)? }
    Ok(t)
} }
fn wave(pcm: bool) -> Result<IMFMediaType> { unsafe {
    let t = MFCreateMediaType()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
    t.SetGUID(&MF_MT_SUBTYPE, if pcm { &MFAudioFormat_PCM } else { &MFAudioFormat_AAC })?;
    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
    if pcm { t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)? }
    t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, if pcm { 192_000 } else { 20_000 })
        .map(|_| t)
} }
fn sample(d: &[u8], at: i64, len: i64) -> Result<IMFSample> { unsafe {
    let b = MFCreateMemoryBuffer(d.len() as u32)?;
    let mut p = std::ptr::null_mut();
    b.Lock(&mut p, None, None)?;
    std::ptr::copy_nonoverlapping(d.as_ptr(), p, d.len());
    b.Unlock()?;
    b.SetCurrentLength(d.len() as u32)?;
    let s = MFCreateSample()?;
    s.AddBuffer(&b)?;
    s.SetSampleTime(at)?;
    s.SetSampleDuration(len)?;
    Ok(s)
} }

/// Turns loose stretches of sound into one without holes. Windows sends nothing while it is quiet.
struct Seam { from: i64, pos: i64 }
impl Seam {
    /// What to write next: pieces of silence and sound, each with its place in samples.
    fn add(&mut self, c: &Chunk) -> Vec<(i64, Arc<[u8]>)> {
        let (len, start) = (c.1.len() as i64 / 4, (c.0 - self.from) * RATE / SEC);
        let mut v = vec![];
        if start + len <= self.pos - RATE / 20 || len == 0 { return v }
        // Small steps are only jitter of the clock.
        if start > self.pos + RATE / 20 { v.extend(self.quiet(start)) }
        // What lies before the start of the clip is cut off.
        let skip = if start < self.pos - RATE / 20 { (self.pos - start).min(len) } else { 0 };
        if skip < len {
            v.push((self.pos, if skip == 0 { c.1.clone() } else { c.1[skip as usize * 4..].into() }));
            self.pos += len - skip;
        }
        v
    }
    fn quiet(&mut self, to: i64) -> Vec<(i64, Arc<[u8]>)> {
        let mut v = vec![];
        while self.pos < to {
            let n = (to - self.pos).min(RATE / 2);
            v.push((self.pos, vec![0u8; n as usize * 4].into()));
            self.pos += n;
        }
        v
    }
}

/// An MP4 being written from packed pictures and plain sound.
struct File { path: PathBuf, w: IMFSinkWriter, vs: u32, au: u32, from: i64, next: u64, late: Option<Piece>, heard: i64, seam: Seam, gap: i64 }
impl File {
    fn new(path: PathBuf, f: &Form, head: &[u8], first: &Piece) -> Result<File> { unsafe {
        let mut at = None;
        MFCreateAttributes(&mut at, 1)?;
        let at = at.unwrap();
        // Otherwise it waits for sound after a second of pictures, for ever if all pictures come first.
        at.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        let w = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &at)?;
        let vt = video(&MFVideoFormat_H264, f.w, f.h, f)?;
        vt.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, head)?;
        let vs = w.AddStream(&vt)?;
        w.SetInputMediaType(vs, &vt, None)?;
        let au = w.AddStream(&wave(false)?)?;
        w.SetInputMediaType(au, &wave(true)?, None)?;
        w.BeginWriting()?;
        Ok(File { path, w, vs, au, from: first.at, next: first.n, late: None, heard: i64::MIN, seam: Seam { from: first.at, pos: 0 }, gap: SEC / f.fps as i64 })
    } }
    fn put(&mut self, p: Piece, until: i64) -> Result<()> { unsafe {
        let s = sample(&p.data, p.at - self.from, (until - p.at).max(1))?;
        if p.key { s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?; }
        self.w.WriteSample(self.vs, &s)
    } }
    /// A picture is written when the next one is there, because only then its length is known.
    fn pictures(&mut self, v: Vec<Piece>) -> Result<()> {
        for p in v {
            self.next = p.n + 1;
            let at = p.at;
            if let Some(q) = self.late.replace(p) { self.put(q, at)? }
        }
        Ok(())
    }
    fn sound(&mut self, v: &[Chunk], end: Option<i64>) -> Result<()> {
        let mut o = vec![];
        for c in v.iter().filter(|c| c.0 > self.heard).filter(|c| end.is_none_or(|e| c.0 < e)) { o.extend(self.seam.add(c)) }
        if let Some(c) = v.last() { self.heard = self.heard.max(c.0) }
        // Sound reaches us within a moment; what is not there after a second was silence.
        let to = end.or(self.late.as_ref().map(|p| p.at - SEC)).map_or(0, |t| (t - self.from) * RATE / SEC);
        o.extend(self.seam.quiet(to));
        for (at, d) in o { unsafe { self.w.WriteSample(self.au, &sample(&d, at * SEC / RATE, d.len() as i64 / 4 * SEC / RATE)?)? } }
        Ok(())
    }
    fn close(mut self, v: &[Chunk]) -> Result<PathBuf> {
        let end = self.late.as_ref().map_or(self.from, |p| p.at) + self.gap;
        self.sound(v, Some(end))?;
        if let Some(p) = self.late.take() { self.put(p, end)? }
        unsafe { self.w.Finalize()? };
        Ok(self.path)
    }
}

/// Everything the speakers play, until `stop`.
fn listen(out: Sound, keep: i64, stop: Arc<AtomicBool>) -> Result<()> { unsafe {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    while !stop.load(Relaxed) {
        // Headphones plugged in or out: begin again with whatever is the speaker now.
        if let Err(x) = hear(&e, &out, keep, &stop) {
            diary(&format!("clip: sound: {x}"));
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
} }
unsafe fn hear(e: &IMMDeviceEnumerator, out: &Sound, keep: i64, stop: &AtomicBool) -> Result<()> { unsafe {
    let dev = e.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let id = dev.GetId()?.to_string().unwrap_or_default();
    let c: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
    let f = WAVEFORMATEX { wFormatTag: 1, nChannels: 2, nSamplesPerSec: RATE as u32, nAvgBytesPerSec: 192_000, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
    c.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 5_000_000, 0, &f, None)?;
    let r: IAudioCaptureClient = c.GetService()?;
    c.Start()?;
    let mut i = 0u32;
    while !stop.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
        i += 1;
        if i % 40 == 0 && e.GetDefaultAudioEndpoint(eRender, eConsole).and_then(|d| d.GetId()).is_ok_and(|x| x.to_string().unwrap_or_default() != id) { break }
        while r.GetNextPacketSize()? > 0 {
            let (mut p, mut n, mut fl, mut at) = (std::ptr::null_mut(), 0, 0, 0u64);
            r.GetBuffer(&mut p, &mut n, &mut fl, None, Some(&mut at))?;
            let len = n as usize * 4;
            let d: Arc<[u8]> = if fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 { vec![0; len].into() } else { std::slice::from_raw_parts(p, len).into() };
            r.ReleaseBuffer(n)?;
            let at = if fl & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 || at == 0 { clock() - n as i64 * SEC / RATE } else { at as i64 };
            let mut o = out.lock().unwrap();
            o.push_back((at, d));
            while o.front().is_some_and(|x| x.0 < at - keep - 4 * SEC) { o.pop_front(); }
        }
    }
    c.Stop()
} }

enum End { Quit, Again, Soft }
struct Job { hwnd: HWND, dir: PathBuf, set: Clips, always: bool, rec: bool, soft: bool, old: bool, cmd: Receiver<String>, saving: Vec<std::thread::JoinHandle<()>> }
/// `--clip WINDOW FOLDER rec|keep`. Lines on the input: "rec" starts and stops a recording, "save" keeps the last seconds;
/// after a tab comes the folder to use from then on.
/// When the input ends, a running recording is finished and the process goes away.
pub fn run(hwnd: &str, dir: &str, how: &str) {
    let h = HWND(hwnd.parse::<isize>().unwrap_or(0) as _);
    let (tx, cmd) = channel();
    std::thread::spawn(move || for l in std::io::stdin().lines() { match l { Ok(l) => if tx.send(l.trim().to_string()).is_err() { break }, Err(_) => break } });
    let mut j = Job { hwnd: h, dir: dir.into(), set: Settings::load().clips, always: how == "keep", rec: how == "rec", soft: std::env::var_os("GAMEHUB_SOFT").is_some(), old: std::env::var_os("GAMEHUB_SOFT").is_some_and(|v| v == "old"), cmd, saving: vec![] };
    let r = (|| -> Result<()> { unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        loop {
            match j.session() {
                Ok(End::Quit) => return Ok(()),
                Ok(End::Again) => std::thread::sleep(Duration::from_millis(400)),
                Ok(End::Soft) => { diary("clip: the graphics chip packs nothing, the processor does it now"); j.soft = true }
                Err(e) if !j.soft => { diary(&format!("clip: {e}; trying without the graphics chip")); j.soft = true }
                Err(e) => return Err(e),
            }
        }
    } })();
    for s in j.saving { let _ = s.join(); }
    if let Err(e) = r { diary(&format!("PROBLEM: clip: {e}")); tone(NO); std::process::exit(1) }
}
fn said(r: Result<PathBuf>, what: &str, t: &[(f32, u32)]) {
    match r {
        Ok(p) => { diary(&format!("{what}: {}", p.display())); tone(t) }
        Err(e) => { diary(&format!("PROBLEM: {what}: {e}")); tone(NO) }
    }
}
impl Job {
    unsafe fn session(&mut self) -> Result<End> { unsafe {
        if !IsWindow(Some(self.hwnd)).as_bool() { return Ok(End::Quit) }
        let l = Look::new(self.hwnd, true)?;
        let b = l.inside();
        let (sw, sh) = ((b.right - b.left) & !1, (b.bottom - b.top) & !1);
        // Minimized: wait until it is back.
        if sw < 64 || sh < 64 {
            std::thread::sleep(Duration::from_millis(600));
            return Ok(if matches!(self.cmd.try_recv(), Err(TryRecvError::Disconnected)) { End::Quit } else { End::Again });
        }
        let f = form(sw, sh, &self.set);
        let keep = if self.always { self.set.secs.clamp(5, 300) as i64 * SEC } else { 2 * SEC };
        let ring = Arc::new(Mutex::new(Ring::default()));
        let out = video(&MFVideoFormat_H264, f.w, f.h, &f)?;
        out.SetUINT32(&MF_MT_MPEG2_PROFILE, if self.old { eAVEncH264VProfile_Base.0 } else { eAVEncH264VProfile_Main.0 } as u32)?;
        let cb: IMFSampleGrabberSinkCallback = Grab { ring: ring.clone(), keep }.into();
        let act = MFCreateSampleGrabberSinkActivate(&out, &cb)?;
        act.SetUINT32(&MF_SAMPLEGRABBERSINK_IGNORE_CLOCK, 1)?;
        let sink: IMFMediaSink = act.ActivateObject()?;
        let mut at = None;
        MFCreateAttributes(&mut at, 4)?;
        let at = at.unwrap();
        let (mut token, mut man) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut man)?;
        let man = man.unwrap();
        man.ResetDevice(&l.d, token)?;
        if !self.soft {
            at.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            at.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &man)?;
        }
        at.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        let wr = MFCreateSinkWriterFromMediaSink(&sink, &at)?;
        // Each picture may only build on earlier ones: the clip is put together in the order they come.
        let (mut how, gop) = (None, f.fps * 2);
        MFCreateAttributes(&mut how, 4)?;
        let how = how.unwrap();
        how.SetUINT32(&CODECAPI_AVEncMPVGOPSize, gop)?;
        if !self.old { how.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?; }
        how.SetUINT32(&CODECAPI_AVLowLatencyMode, 1)?;
        wr.SetInputMediaType(0, &video(&MFVideoFormat_RGB32, sw, sh, &f)?, &how)?;
        wr.BeginWriting()?;
        let stop = Arc::new(AtomicBool::new(false));
        let snd: Sound = Default::default();
        let ear = { let (s, t) = (snd.clone(), stop.clone()); std::thread::spawn(move || listen(s, keep, t)) };
        let (tx, rx) = sync_channel::<()>(1);
        l.pool.FrameArrived(&TypedEventHandler::new(move |_, _| { let _ = tx.try_send(()); Ok(()) }))?;
        l.ses.StartCapture()?;
        diary(&format!("clip: watching {sw}x{sh}, kept as {}x{} at {} FPS, {} Mbit{}", f.w, f.h, f.fps, f.mbit, if self.soft { ", by the processor" } else { "" }));
        let r = self.watch(&l, b, (sw, sh), &f, &ring, &snd, &wr, &rx);
        stop.store(true, Relaxed);
        let _ = ear.join();
        drop(l);
        let _ = wr.Flush(0);
        drop(wr);
        let _ = sink.Shutdown();
        r
    } }

    #[allow(clippy::too_many_arguments)]
    unsafe fn watch(&mut self, l: &Look, b: D3D11_BOX, (sw, sh): (u32, u32), f: &Form, ring: &Mutex<Ring>, snd: &Sound, wr: &IMFSinkWriter, rx: &Receiver<()>) -> Result<End> { unsafe {
        let gap = SEC / f.fps as i64;
        let (began, mut next, mut sent, mut last) = (clock(), 0i64, 0u64, 0i64);
        let mut file: Option<File> = None;
        let mut pic: Option<ID3D11Texture2D> = None;
        let desc = D3D11_TEXTURE2D_DESC { BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, ..plain(sw, sh) };
        let sound = || snd.lock().unwrap().iter().cloned().collect::<Vec<_>>();
        let end = loop {
            let _ = rx.recv_timeout(Duration::from_millis(30));
            let mut t = clock();
            let (mut end, mut new) = (None, false);
            while let Ok(fr) = l.pool.TryGetNextFrame() {
                let s = fr.ContentSize()?;
                if (s.Width, s.Height) != (l.size.Width, l.size.Height) { end = Some(End::Again) }
                // A little early is fine: a game at 31 pictures a second would lose every other one otherwise.
                else if let Some(at) = fr.SystemRelativeTime().ok().map(|x| x.Duration.max(last + 1)).filter(|at| *at >= next - gap / 4 && end.is_none() && !new) {
                    t = at;
                    new = true;
                    let mut tex = None;
                    l.d.CreateTexture2D(&desc, None, Some(&mut tex))?;
                    let tex = tex.unwrap();
                    l.c.CopySubresourceRegion(&tex, 0, 0, 0, 0, &texture(&fr)?, 0, Some(&D3D11_BOX { right: b.left + sw, bottom: b.top + sh, ..b }));
                    pic = Some(tex);
                }
                let _ = fr.Close();
            }
            // A picture that stands still is sent again now and then, or the clip would end with it.
            if let Some(tex) = pic.as_ref().filter(|_| new || t - last > SEC / 4) {
                let (done, when) = { let r = ring.lock().unwrap(); (r.count, r.last) };
                // A chip that can't keep up loses pictures, not memory.
                if sent - done.min(sent) < 16 || (t - when.max(began) > SEC && t - last.max(began) > SEC) {
                    let m = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
                    m.SetCurrentLength(m.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
                    let s = MFCreateSample()?;
                    s.AddBuffer(&m)?;
                    s.SetSampleTime(t)?;
                    s.SetSampleDuration(gap)?;
                    wr.WriteSample(0, &s)?;
                    sent += 1;
                    last = t;
                    next = (next + gap).max(t - gap);
                }
            }
            if !self.soft && sent > 5 && t - began > 4 * SEC && ring.lock().unwrap().count == 0 { end = Some(End::Soft) }
            // A chip that mixes the order anyway gets the older kind of H.264, which has only one order.
            if !self.old && ring.lock().unwrap().mixed { self.old = true; diary("clip: pictures came out of order, using the simple profile"); end = Some(End::Again) }
            loop {
                match self.cmd.try_recv() {
                    Ok(c) => {
                        let (what, dir) = c.split_once('\t').unwrap_or((&c, ""));
                        if !dir.is_empty() { self.dir = dir.into() }
                        match what {
                            "rec" => self.rec = !self.rec,
                            "save" => self.save(f, ring, &sound()),
                            _ => {}
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => { end = Some(End::Quit); break }
                }
            }
            if !IsWindow(Some(self.hwnd)).as_bool() { end = Some(End::Quit) }
            if self.rec && file.is_none() {
                let (head, first) = { let r = ring.lock().unwrap(); (r.head.clone(), r.v.iter().rev().find(|p| p.key).cloned()) };
                if let Some(p) = first {
                    let to = fresh(&self.dir, " recording.mp4").map_err(|e| Error::new(HRESULT(0x80004005u32 as i32), e))?;
                    file = Some(File::new(to, f, &head, &p)?);
                    std::thread::spawn(|| tone(START));
                }
            }
            if let Some(x) = &mut file {
                let v: Vec<Piece> = ring.lock().unwrap().v.iter().filter(|p| p.n >= x.next).cloned().collect();
                if !v.is_empty() {
                    x.pictures(v)?;
                    x.sound(&sound(), None)?;
                }
            }
            if let Some(x) = file.take_if(|_| !self.rec || end.is_some()) {
                said(x.close(&sound()), "recording", STOP);
            }
            if !self.rec && !self.always && end.is_none() { end = Some(End::Quit) }
            if let Some(e) = end { break e }
        };
        Ok(end)
    } }

    /// The last seconds become a file, beside the running work.
    fn save(&mut self, f: &Form, ring: &Mutex<Ring>, snd: &[Chunk]) {
        let (head, v) = { let r = ring.lock().unwrap(); (r.head.clone(), r.v.iter().cloned().collect::<Vec<_>>()) };
        let (f, snd, dir) = (*f, snd.to_vec(), self.dir.clone());
        self.saving.push(std::thread::spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            let r = match v.iter().position(|p| p.key) {
                Some(i) => fresh(&dir, " clip.mp4").map_err(|e| Error::new(HRESULT(0x80004005u32 as i32), e)).and_then(|p| {
                    let mut x = File::new(p, &f, &head, &v[i])?;
                    x.pictures(v[i..].to_vec())?;
                    x.close(&snd)
                }),
                None => Err(Error::new(HRESULT(0x80004005u32 as i32), "nothing in memory yet")),
            };
            said(r, "clip", KEPT);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keys() {
        assert_eq!(key("Ctrl+Shift+F9"), Some((6, 0x78)));
        assert_eq!(key("F12"), Some((0, 0x7B)));
        assert_eq!(key("Alt+K"), Some((1, 0x4B)));
        for t in ["", "K", "Shift+K", "Ctrl", "Ctrl+", "F13", "Ctrl+A+B", "Ctrl+ä"] { assert_eq!(key(t), None, "{t}") }
        let c = Clips::default();
        for t in [&c.shot, &c.rec, &c.save] { assert!(key(t).is_some(), "{t}") }
    }
    #[test]
    fn sizes() {
        let c = |height| Clips { height, ..Default::default() };
        let s = |w, h, c: &Clips| { let f = form(w, h, c); (f.w, f.h) };
        assert_eq!(s(2560, 1440, &c(1080)), (1920, 1080));
        assert_eq!(s(1280, 720, &c(1080)), (1280, 720));
        assert_eq!(s(2560, 1600, &c(0)), (2560, 1600));
        assert_eq!(s(5120, 1440, &c(0)), (4096, 1152));
        assert_eq!(s(1366, 768, &c(720)), (1280, 720));
        let c = Clips { dir: "D:\\Clips".into(), ..Default::default() };
        assert_eq!(folder(&c, "Who: me?", false), Path::new("D:\\Clips\\Who_ me_"));
        assert_eq!(folder(&c, "Who: me?", true), Path::new("D:\\Clips\\Other"));
    }
    /// Sound with holes becomes one stretch, and nothing from before the clip gets in.
    #[test]
    fn silence_is_filled() {
        let chunk = |ms: i64, n: i64| -> Chunk { (ms * SEC / 1000, vec![1u8; n as usize * 4].into()) };
        let mut s = Seam { from: SEC, pos: 0 };
        let mut all = vec![];
        // Ends before the start; reaches into it; fits on; a second of nothing; a little jitter.
        for c in [chunk(500, 4800), chunk(900, 9600), chunk(1100, 4800), chunk(2200, 4800), chunk(2303, 4800)] { all.extend(s.add(&c)) }
        let mut at = 0;
        for (p, d) in &all { assert_eq!(*p, at); at += d.len() as i64 / 4 }
        assert_eq!(at, s.pos);
        assert_eq!(all[0], (0, vec![1u8; 4800 * 4].into()));
        let quiet: i64 = all.iter().filter(|x| x.1[0] == 0).map(|x| x.1.len() as i64 / 4).sum();
        assert_eq!(quiet, 48_000);
        s.quiet(3 * RATE);
        assert_eq!(s.pos, 3 * RATE);
    }
    /// Memory holds whole groups only, and not more than asked for.
    #[test]
    fn old_pictures_leave_in_groups() {
        let mut r = Ring::default();
        for i in 0..100i64 {
            let full = i % 10 == 0;
            r.add(i * SEC / 10, if full { &[0, 0, 1, 7, 9, 0, 0, 1, 8, 9, 0, 0, 1, 5, 1] } else { &[0, 0, 1, 1, 1] }, 3 * SEC);
        }
        assert_eq!(r.head, [0, 0, 1, 7, 9, 0, 0, 1, 8, 9]);
        assert!(r.v[0].key && (30..=41).contains(&r.v.len()), "{}", r.v.len());
        assert_eq!(r.v.back().unwrap().n, 99);
    }
    /// By hand: GAMEHUB_MP4=file, says what is in it and saves a picture from its middle beside it.
    #[test]
    #[ignore]
    fn look_into_a_clip() { unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        let p = std::env::var("GAMEHUB_MP4").unwrap();
        let mut a = None;
        MFCreateAttributes(&mut a, 1).unwrap();
        let a = a.unwrap();
        a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).unwrap();
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(&p), &a).unwrap();
        let (vs, au) = (MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32);
        let t = MFCreateMediaType().unwrap();
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).unwrap();
        r.SetCurrentMediaType(vs, None, &t).unwrap();
        r.SetCurrentMediaType(au, None, &wave(true).unwrap()).unwrap();
        let s = r.GetCurrentMediaType(vs).unwrap().GetUINT64(&MF_MT_FRAME_SIZE).unwrap();
        let (w, h) = ((s >> 32) as u32, s as u32);
        let read = |st: u32| { let (mut fl, mut at, mut s) = (0, 0, None); r.ReadSample(st, 0, None, Some(&mut fl), Some(&mut at), Some(&mut s)).unwrap(); (fl & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0, at, s) };
        let bytes = |s: IMFSample| { let b = s.ConvertToContiguousBuffer().unwrap(); let (mut p, mut n) = (std::ptr::null_mut(), 0); b.Lock(&mut p, None, Some(&mut n)).unwrap(); let v = std::slice::from_raw_parts(p, n as usize).to_vec(); b.Unlock().unwrap(); v };
        let (mut pics, mut first, mut last, mut most) = (vec![], 0, 0, 0);
        loop { let (end, at, s) = read(vs); if let Some(s) = s { if pics.is_empty() { first = at } else { most = most.max(at - last) } last = at; pics.push((at, s)); if pics.len() > 400 { pics.remove(1); } } if end { break } }
        let n = pics.len();
        let (at, s) = pics.swap_remove(n / 2);
        let d = bytes(s);
        // The chip works in blocks of 16, so there is more in memory than the picture has.
        let row = (w as usize).next_multiple_of(16) * 4;
        image::RgbImage::from_fn(w, h, |x, y| { let i = y as usize * row + x as usize * 4; image::Rgb([d[i + 2], d[i + 1], d[i]]) }).save(format!("{p}.png")).unwrap();
        let (mut len, mut loud, mut from) = (0usize, vec![], None);
        loop { let (end, at, s) = read(au); if let Some(s) = s { from.get_or_insert(at); for c in bytes(s).chunks(19200) { let m = c.chunks_exact(2).map(|x| (i16::from_le_bytes([x[0], x[1]]) as i32).abs()).max().unwrap_or(0); if m > 300 { loud.push(((len as f32 / 19200.0).round() / 10.0, m)) } len += c.len() } } if end { break } }
        println!("{p}: {w}x{h}, {n} pictures from {:.2} to {:.2} s, longest gap {:.0} ms, picture from {:.2} s; sound from {:?}, {:.2} s, loud at {:?}", first as f64 / 1e7, last as f64 / 1e7, most as f64 / 1e4, at as f64 / 1e7, from, len as f64 / 192000.0, loud);
    } }
}
