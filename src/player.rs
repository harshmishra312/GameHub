//! Plays a clip for the gallery. Windows' own media engine does the work, sound included, on a thread of its
//! own; the window only takes the newest picture. Everything ends when the `Player` is dropped.
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::Common::*};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::core::*;

enum Msg { Play, Pause, Seek(f64), Volume(f64), Fit(u32, u32), Event(u32), Quit }

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct State {
    pub at: f64,
    pub len: f64,
    pub playing: bool,
    pub ended: bool,
    pub failed: bool,
    /// How many pictures were shown so far.
    pub shown: u32,
}
/// A picture as rows of red, green, blue and 255.
pub struct Frame { pub w: usize, pub h: usize, pub rgba: Vec<u8> }

type Shared = Arc<Mutex<(State, Option<Frame>)>>;
pub struct Player { tx: Sender<Msg>, shared: Shared }
impl Player {
    /// Starts to play at once. `wake` is called for every new picture.
    pub fn open(p: &Path, volume: f64, fit: (u32, u32), wake: impl Fn() + Send + 'static) -> Player {
        let (tx, rx) = channel();
        let shared = Shared::default();
        let (s, t, p) = (shared.clone(), tx.clone(), HSTRING::from(p));
        std::thread::spawn(move || {
            let r = unsafe { run(&p, volume, fit, &s, t, rx, &wake) };
            if let Err(e) = r {
                crate::util::diary(&format!("PROBLEM: gallery: a clip did not play: {e}"));
                s.lock().unwrap().0.failed = true;
                wake();
            }
        });
        Player { tx, shared }
    }
    pub fn state(&self) -> State { self.shared.lock().unwrap().0 }
    /// The newest picture, once.
    pub fn frame(&self) -> Option<Frame> { self.shared.lock().unwrap().1.take() }
    pub fn play(&self, on: bool) { let _ = self.tx.send(if on { Msg::Play } else { Msg::Pause }); }
    pub fn seek(&self, to: f64) { let _ = self.tx.send(Msg::Seek(to)); }
    pub fn volume(&self, v: f64) { let _ = self.tx.send(Msg::Volume(v)); }
    /// The room there is on the screen, so no larger picture is made than is seen.
    pub fn fit(&self, w: u32, h: u32) { let _ = self.tx.send(Msg::Fit(w, h)); }
}
impl Drop for Player { fn drop(&mut self) { let _ = self.tx.send(Msg::Quit); } }

#[implement(IMFMediaEngineNotify)]
struct Ear(Sender<Msg>);
impl IMFMediaEngineNotify_Impl for Ear_Impl {
    fn EventNotify(&self, e: u32, _: usize, _: u32) -> Result<()> { let _ = self.0.send(Msg::Event(e)); Ok(()) }
}

/// The largest size with the same shape that fits; never larger than the clip itself.
fn fitted((w, h): (u32, u32), (fw, fh): (u32, u32)) -> (u32, u32) {
    let k = (fw as f64 / w as f64).min(fh as f64 / h as f64).min(1.0);
    (((w as f64 * k).round() as u32).max(2), ((h as f64 * k).round() as u32).max(2))
}

unsafe fn run(path: &HSTRING, volume: f64, mut fit: (u32, u32), out: &Shared, tx: Sender<Msg>, rx: Receiver<Msg>, wake: &dyn Fn()) -> Result<()> { unsafe {
    CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
    let (mut d, mut c) = (None, None);
    D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c))
        .or_else(|_| D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)))?;
    let (d, c): (ID3D11Device, ID3D11DeviceContext) = (d.unwrap(), c.unwrap());
    let _ = d.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
    let (mut token, mut m) = (0, None);
    MFCreateDXGIDeviceManager(&mut token, &mut m)?;
    let m = m.unwrap();
    m.ResetDevice(&d, token)?;
    let mut a = None;
    MFCreateAttributes(&mut a, 3)?;
    let a = a.unwrap();
    let ear: IMFMediaEngineNotify = Ear(tx).into();
    a.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &ear)?;
    a.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &m)?;
    a.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
    let f: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
    let e = f.CreateInstance(0, &a)?;
    // Handed over as an open file, because a name may hold signs that mean something else in an address.
    let file = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, path)?;
    e.cast::<IMFMediaEngineEx>()?.SetSourceFromByteStream(&file, &BSTR::from("clip.mp4"))?;
    let _ = e.SetVolume(volume);
    e.Play()?;
    let r = watch(&e, &d, &c, &mut fit, out, &rx, wake);
    let _ = e.Shutdown();
    let _ = file.Close();
    r
} }

unsafe fn watch(e: &IMFMediaEngine, d: &ID3D11Device, c: &ID3D11DeviceContext, fit: &mut (u32, u32), out: &Shared, rx: &Receiver<Msg>, wake: &dyn Fn()) -> Result<()> { unsafe {
    let mut tex: Option<(ID3D11Texture2D, ID3D11Texture2D, u32, u32)> = None;
    let (mut ready, mut again) = (false, false);
    loop {
        // Waiting is exact to about a millisecond this way; the channel's own waiting is not.
        let first = if out.lock().unwrap().0.playing { std::thread::sleep(Duration::from_millis(4)); rx.try_recv().ok() } else { rx.recv_timeout(Duration::from_millis(40)).ok() };
        for m in first.into_iter().chain(rx.try_iter()) {
            match m {
                Msg::Quit => return Ok(()),
                Msg::Play => { if e.IsEnded().as_bool() { let _ = e.SetCurrentTime(0.0); } e.Play()? }
                Msg::Pause => e.Pause()?,
                Msg::Seek(t) => { let _ = e.SetCurrentTime(t); }
                Msg::Volume(v) => { let _ = e.SetVolume(v); }
                Msg::Fit(w, h) => if *fit != (w, h) { *fit = (w, h); tex = None; again = true },
                Msg::Event(n) if n == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 => return Err(e.GetError().map(|x| x.GetExtendedErrorCode().err().unwrap_or_else(|| Error::from(HRESULT(0x80004005u32 as i32)))).unwrap_or_else(|x| x)),
                Msg::Event(n) => ready |= n == MF_MEDIA_ENGINE_EVENT_LOADEDDATA.0 as u32,
            }
        }
        let (len, was) = (e.GetDuration(), out.lock().unwrap().0);
        let now = State { at: e.GetCurrentTime(), len: if len.is_finite() { len } else { 0.0 }, playing: !e.IsPaused().as_bool() && !e.IsEnded().as_bool(), ended: e.IsEnded().as_bool(), ..was };
        out.lock().unwrap().0 = now;
        if (now.playing, now.ended, now.len) != (was.playing, was.ended, was.len) { wake() }
        let mut at = 0;
        // S_FALSE, "nothing new", looks like success to the wrapper, so the answer is read directly.
        let new = (Interface::vtable(e).OnVideoStreamTick)(Interface::as_raw(e), &mut at) == HRESULT(0);
        if !ready || !(new || std::mem::take(&mut again)) { continue }
        if tex.is_none() {
            let (mut w, mut h) = (0, 0);
            e.GetNativeVideoSize(Some(&mut w), Some(&mut h))?;
            if w == 0 || h == 0 { continue }
            let (w, h) = fitted((w, h), *fit);
            let t = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, CPUAccessFlags: 0, MiscFlags: 0 };
            let (mut a, mut b) = (None, None);
            d.CreateTexture2D(&t, None, Some(&mut a))?;
            d.CreateTexture2D(&D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..t }, None, Some(&mut b))?;
            tex = Some((a.unwrap(), b.unwrap(), w, h));
        }
        let (a, b, w, h) = tex.as_ref().unwrap();
        e.TransferVideoFrame(a, None, &RECT { left: 0, top: 0, right: *w as i32, bottom: *h as i32 }, Some(&MFARGB { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbAlpha: 255 }))?;
        c.CopyResource(b, a);
        let mut p = D3D11_MAPPED_SUBRESOURCE::default();
        c.Map(b, 0, D3D11_MAP_READ, 0, Some(&mut p))?;
        let (w, h) = (*w as usize, *h as usize);
        let mut rgba = vec![255u8; w * h * 4];
        for (y, row) in rgba.chunks_exact_mut(w * 4).enumerate() {
            let src = std::slice::from_raw_parts((p.pData as *const u8).add(y * p.RowPitch as usize), w * 4);
            for (o, i) in row.chunks_exact_mut(4).zip(src.chunks_exact(4)) { (o[0], o[1], o[2]) = (i[2], i[1], i[0]) }
        }
        c.Unmap(b, 0);
        let mut o = out.lock().unwrap();
        o.0.shown += 1;
        o.1 = Some(Frame { w, h, rgba });
        drop(o);
        wake();
    }
} }

/// How long an MP4 file is, in seconds, read from its own header. None while it is still being written.
pub fn length(p: &Path) -> Option<f64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p).ok()?;
    let (mut at, mut end) = (0u64, f.metadata().ok()?.len());
    while at + 8 <= end {
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8]).ok()?;
        let (mut n, mut head) = (u32::from_be_bytes(h[..4].try_into().ok()?) as u64, 8);
        if n == 1 { f.read_exact(&mut h[8..]).ok()?; n = u64::from_be_bytes(h[8..].try_into().ok()?); head = 16 }
        if n == 0 { n = end - at }
        if n < head { return None }
        match &h[4..8] {
            b"moov" => { end = end.min(at + n); at += head; continue }
            b"mvhd" => {
                let mut b = [0u8; 32];
                f.read_exact(&mut b).ok()?;
                let u = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as u64;
                let (scale, len) = if b[0] == 1 { (u(20), u(24) << 32 | u(28)) } else { (u(12), u(16)) };
                return (scale > 0).then(|| len as f64 / scale as f64);
            }
            _ => at = at.checked_add(n)?,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes() {
        assert_eq!(fitted((1920, 1080), (960, 900)), (960, 540));
        assert_eq!(fitted((640, 480), (1920, 1080)), (640, 480), "never blown up");
        assert_eq!(fitted((3440, 1440), (1000, 300)), (717, 300));
    }
    #[test]
    fn reads_the_length() {
        let b = |k: &[u8], d: &[u8]| [&(d.len() as u32 + 8).to_be_bytes()[..], k, d].concat();
        let old = [&[0u8; 12][..], &1000u32.to_be_bytes(), &12_500u32.to_be_bytes(), &[0; 80]].concat();
        let new = [&[1u8, 0, 0, 0][..], &[0; 16], &1000u32.to_be_bytes(), &61_000u64.to_be_bytes(), &[0; 80]].concat();
        let f = std::env::temp_dir().join(format!("gh-len-{}.mp4", std::process::id()));
        let try_it = |d: Vec<u8>| { std::fs::write(&f, d).unwrap(); length(&f) };
        let big = [&1u32.to_be_bytes()[..], b"mdat", &24u64.to_be_bytes(), &[7; 8]].concat();
        assert_eq!(try_it([b(b"ftyp", b"mp42"), big, b(b"moov", &b(b"mvhd", &old))].concat()), Some(12.5));
        assert_eq!(try_it(b(b"moov", &[b(b"free", b""), b(b"mvhd", &new)].concat())), Some(61.0));
        assert_eq!(try_it([b(b"ftyp", b"mp42"), b(b"mdat", &[1; 40])].concat()), None, "still being written");
        assert_eq!(try_it(vec![0, 0, 0, 3, 1, 2, 3, 4, 5]), None, "broken");
        std::fs::remove_file(f).unwrap();
    }
    /// By hand: GAMEHUB_MP4=file plays it without a sound, jumps, pauses, and says what came.
    #[test]
    #[ignore]
    fn play_a_clip() {
        let p = std::path::PathBuf::from(std::env::var("GAMEHUB_MP4").unwrap());
        let t = std::time::Instant::now();
        let q = Player::open(&p, 0.0, (960, 540), || {});
        let nap = |ms| std::thread::sleep(Duration::from_millis(ms));
        while q.state().shown == 0 && !q.state().failed && t.elapsed().as_secs() < 10 { nap(5) }
        println!("first picture after {} ms, length {:?}, {:?}", t.elapsed().as_millis(), length(&p), q.state());
        let a = q.state(); nap(2000); let b = q.state();
        println!("2 s: {} pictures, clock moved {:.2} s", b.shown - a.shown, b.at - a.at);
        q.play(false); nap(300); let a = q.state(); nap(300);
        assert!(!a.playing && q.state().at == a.at, "stands still");
        q.seek(1.0); nap(500);
        let b = q.state();
        println!("jumped while standing: {b:?}, {} new pictures", b.shown - a.shown);
        assert!((b.at - 1.0).abs() < 0.2 && b.shown > a.shown);
        let f = q.frame().unwrap();
        image::save_buffer(format!("{}.played.png", p.display()), &f.rgba, f.w as u32, f.h as u32, image::ExtendedColorType::Rgba8).unwrap();
        q.seek(b.len - 0.5); q.play(true); nap(1500);
        assert!(q.state().ended, "{:?}", q.state());
        q.play(true); nap(500);
        assert!(q.state().playing && q.state().at < 1.5, "starts over: {:?}", q.state());
    }
}
