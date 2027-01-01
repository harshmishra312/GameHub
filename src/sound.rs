//! Short sounds for the window. One small thread mixes them; it opens the speakers when there is
//! something to play and lets go of them soon after, so GameHub costs nothing while it is quiet.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{LazyLock, Mutex};

/// Later ones win when a frame asks for more than one.
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum Sound { Click = 1, Off, On, Unfold, Page, Back, Open, Danger, Done, Unpack, Unpacked, Play, Error, Level, Monkey }
const ALL: [(Sound, &str); 15] = [
    (Sound::Click, "click"), (Sound::Off, "off"), (Sound::On, "on"), (Sound::Unfold, "unfold"), (Sound::Page, "page"), (Sound::Back, "back"),
    (Sound::Open, "open"), (Sound::Danger, "danger"), (Sound::Done, "done"), (Sound::Unpack, "unpack"), (Sound::Unpacked, "unpacked"), (Sound::Play, "play"), (Sound::Error, "error"), (Sound::Level, "level"), (Sound::Monkey, "monkey"),
];
impl Sound {
    fn name(self) -> &'static str { ALL[self as usize - 1].1 }
    fn from(n: u8) -> Option<Sound> { ALL.get((n as usize).wrapping_sub(1)).map(|s| s.0) }
    /// News, not an answer to a click: also heard while the window is minimized.
    fn news(self) -> bool { matches!(self, Sound::Done | Sound::Unpacked | Sound::Error) }
}

const RATE: u32 = 44100;
static WANT: AtomicU8 = AtomicU8::new(0);
/// The loudness as the bits of an f32; 0 is off.
static LOUD: AtomicU32 = AtomicU32::new(0);

/// From the percent in Settings to what samples are multiplied by, for everything in GameHub that
/// makes a sound. Ears hear loudness in steps, so the slider follows a curve.
pub fn gain(on: bool, percent: f32) -> f32 {
    if on { (percent / 100.0).clamp(0.0, 1.0).powi(2) } else { 0.0 }
}
pub fn set(on: bool, percent: f32) { LOUD.store(gain(on, percent).to_bits(), Ordering::Relaxed) }
/// Asks for a sound in this frame; `frame` plays the most important one.
pub fn want(s: Sound) { WANT.fetch_max(s as u8, Ordering::Relaxed); }
/// At the end of every frame. `clicked` is any other button; `away` is a minimized window.
pub fn frame(clicked: bool, away: bool) {
    let n = WANT.swap(0, Ordering::Relaxed);
    if let Some(s) = pick(n, clicked, away) { play(s) }
}
fn pick(n: u8, clicked: bool, away: bool) -> Option<Sound> {
    Sound::from(n).or(clicked.then_some(Sound::Click)).filter(|s| !away || s.news())
}
fn play(s: Sound) {
    static TO: LazyLock<Option<Mutex<Sender<Sound>>>> = LazyLock::new(|| {
        let (t, r) = channel();
        std::thread::Builder::new().name("sound".into()).spawn(move || mixer(r)).ok().map(|_| Mutex::new(t))
    });
    if f32::from_bits(LOUD.load(Ordering::Relaxed)) <= 0.0 { return }
    if let Some(Ok(t)) = TO.as_ref().map(|t| t.lock()) { let _ = t.send(s); }
}

/// One sound, still as the 16-bit samples of the file. In a wide one left and right take turns.
struct Take<'a> { pcm: &'a [u8], wide: bool }
impl Take<'_> {
    /// Left and right at one moment, None after the end.
    fn at(&self, i: usize) -> Option<[f32; 2]> {
        let one = |n: usize| self.pcm.get(n * 2..n * 2 + 2).map(|x| i16::from_le_bytes([x[0], x[1]]) as f32 / 32768.0);
        if self.wide { Some([one(i * 2)?, one(i * 2 + 1)?]) } else { one(i).map(|x| [x; 2]) }
    }
    fn len(&self) -> usize { self.pcm.len() / if self.wide { 4 } else { 2 } }
}

/// The sounds in one file: "GHS1", how many, then name (8 bytes), start and length for each, then 16-bit samples.
/// The highest bit of the length says that the sound is wide.
fn unpack(b: &[u8]) -> Option<HashMap<&str, Take<'_>>> {
    let num = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize);
    if b.get(..4)? != b"GHS1" { return None }
    let n = num(4)?;
    let pcm = b.get(8 + n.checked_mul(16)?..)?;
    let mut m = HashMap::new();
    for i in 0..n {
        let at = 8 + i * 16;
        let name = std::str::from_utf8(b.get(at..at + 8)?).ok()?.trim_end_matches('\0');
        let (s, l) = (num(at + 8)?, num(at + 12)?);
        let (l, wide) = (l & 0x7fff_ffff, l >> 31 == 1);
        let pcm = pcm.get(s.checked_mul(2)?..s.checked_add(l)?.checked_mul(2)?)?;
        m.insert(name, Take { pcm, wide });
    }
    Some(m)
}

/// Adds what is playing into one block, left and right in turns. A sum that gets too loud is bent, not cut.
fn mix(out: &mut [i16], now: &mut Vec<(Sound, usize)>, all: &HashMap<&str, Take>, g: f32) {
    let mut sum = vec![0f32; out.len()];
    now.retain_mut(|(s, at)| {
        let Some(d) = all.get(s.name()) else { return false };
        for (i, o) in sum.chunks_exact_mut(2).enumerate() {
            let Some(x) = d.at(*at + i) else { break };
            o[0] += x[0] * g;
            o[1] += x[1] * g;
        }
        *at += out.len() / 2;
        *at < d.len()
    });
    for (o, x) in out.iter_mut().zip(sum) {
        let a = x.abs();
        let y = if a > 0.8 { x.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh()) } else { x };
        *o = (y * 32767.0) as i16;
    }
}

/// Moments in a block; each has a left and a right sample.
const BLOCK: usize = 512;
const BLOCKS: usize = 5;
fn mixer(r: Receiver<Sound>) {
    let Some(all) = unpack(include_bytes!("../assets/sounds.bin")) else { return };
    while let Ok(first) = r.recv() {
        let mut now = vec![(first, 0)];
        // Without speakers it stays quiet; what was asked meanwhile is dropped.
        let Some(mut o) = Out::open() else { while r.try_recv().is_ok() {} continue };
        let mut quiet = 0;
        // Two silent seconds, then the speakers are let go.
        while quiet < 2 * RATE as usize / BLOCK {
            while let Ok(s) = r.try_recv() {
                // The same sound again starts over instead of piling up.
                now.retain(|x| x.0 != s);
                now.push((s, 0));
            }
            if now.is_empty() { quiet += 1 } else { quiet = 0 }
            let g = f32::from_bits(LOUD.load(Ordering::Relaxed));
            if !o.write(|b| mix(b, &mut now, &all, g)) { break }
        }
    }
    // The sender lives as long as the program.
}

/// The speakers, through Windows' oldest and simplest way in.
struct Out {
    h: windows_sys::Win32::Media::Audio::HWAVEOUT,
    ev: windows_sys::Win32::Foundation::HANDLE,
    // Boxed: Windows keeps pointers to both until the device is closed.
    heads: Box<[windows_sys::Win32::Media::Audio::WAVEHDR; BLOCKS]>,
    data: Box<[[i16; BLOCK * 2]; BLOCKS]>,
    next: usize,
}
impl Out {
    fn open() -> Option<Out> {
        use windows_sys::Win32::Media::Audio::*;
        use windows_sys::Win32::System::Threading::CreateEventW;
        unsafe {
            let f = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
            let ev = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
            if ev.is_null() { return None }
            let mut h = std::mem::zeroed();
            if waveOutOpen(&mut h, WAVE_MAPPER, &f, ev as usize, 0, CALLBACK_EVENT) != 0 {
                windows_sys::Win32::Foundation::CloseHandle(ev);
                return None;
            }
            let mut o = Out { h, ev, heads: Box::new(std::mem::zeroed()), data: Box::new([[0; BLOCK * 2]; BLOCKS]), next: 0 };
            for i in 0..BLOCKS {
                o.heads[i].lpData = o.data[i].as_mut_ptr() as _;
                o.heads[i].dwBufferLength = (BLOCK * 4) as u32;
                if waveOutPrepareHeader(h, &mut o.heads[i], size_of::<WAVEHDR>() as u32) != 0 { return None }
            }
            Some(o)
        }
    }
    /// Waits for a free block, fills it and hands it over. False when the device is gone.
    fn write(&mut self, fill: impl FnOnce(&mut [i16])) -> bool {
        use windows_sys::Win32::Media::Audio::*;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        let i = self.next;
        // Windows changes the flags behind our back, in a struct without padding.
        let busy = |h: *const WAVEHDR| unsafe { std::ptr::read_unaligned(&raw const (*h).dwFlags) } & WHDR_INQUEUE != 0;
        let mut tries = 0;
        while busy(&raw const self.heads[i]) {
            unsafe { WaitForSingleObject(self.ev, 100) };
            tries += 1;
            if tries > 20 { return false }
        }
        fill(&mut self.data[i]);
        self.next = (i + 1) % BLOCKS;
        unsafe { waveOutWrite(self.h, &mut self.heads[i], size_of::<WAVEHDR>() as u32) == 0 }
    }
}
impl Drop for Out {
    fn drop(&mut self) {
        use windows_sys::Win32::Media::Audio::*;
        unsafe {
            waveOutReset(self.h);
            for h in self.heads.iter_mut() { waveOutUnprepareHeader(self.h, h, size_of::<WAVEHDR>() as u32); }
            waveOutClose(self.h);
            windows_sys::Win32::Foundation::CloseHandle(self.ev);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_sound_is_in_the_file() {
        let m = unpack(include_bytes!("../assets/sounds.bin")).unwrap();
        assert_eq!(m.len(), ALL.len());
        for (i, (s, n)) in ALL.into_iter().enumerate() {
            assert_eq!(s as usize, i + 1, "{n}");
            assert_eq!((s.name(), Sound::from(s as u8)), (n, Some(s)));
            let d = &m[n];
            let most = if s == Sound::Monkey { 20 } else { 6 };
            assert!((2000..=most * RATE as usize).contains(&d.len()), "{n}: {} samples", d.len());
            assert_eq!(d.wide, s == Sound::Monkey, "{n}");
            assert!(d.at(d.len()).is_none());
            assert!(d.at(d.len() - 1).unwrap().iter().all(|x| x.abs() < 0.01), "{n} ends with a crack");
            assert!((0..d.len()).all(|i| d.at(i).unwrap().iter().all(|x| x.abs() <= 0.9)), "{n} is too loud");
        }
        assert_eq!((Sound::from(0), Sound::from(16)), (None, None));
    }
    #[test]
    fn a_damaged_file_is_refused() {
        let mut b = b"GHS1\x01\0\0\0click\0\0\0\0\0\0\0\x02\0\0\0".to_vec();
        b.extend([0, 64, 0, 192]);
        let m = unpack(&b).unwrap();
        assert_eq!([0, 1, 2].map(|i| m["click"].at(i)), [Some([0.5; 2]), Some([-0.5; 2]), None]);
        for n in 0..b.len() { assert!(unpack(&b[..n]).is_none(), "cut after {n}") }
        assert!(unpack(b"RIFF0000").is_none());
    }
    #[test]
    fn sounds_are_added_and_end() {
        let raw = |v: &[i16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let (a, b, c) = (raw(&[8192; 4]), raw(&[8192; 2]), raw(&[29491; 8]));
        let all = HashMap::from([("click", Take { pcm: &a, wide: false }), ("page", Take { pcm: &b, wide: false }), ("error", Take { pcm: &c, wide: false })]);
        // "level" isn't in the file.
        let mut now = vec![(Sound::Click, 0), (Sound::Page, 0), (Sound::Level, 0)];
        let mut o = [0i16; 6];
        mix(&mut o, &mut now, &all, 1.0);
        assert_eq!(o, [16383, 16383, 16383, 16383, 8191, 8191]);
        assert_eq!(now, [(Sound::Click, 3)]);
        mix(&mut o, &mut now, &all, 1.0);
        assert_eq!(o, [8191, 8191, 0, 0, 0, 0]);
        assert!(now.is_empty());
        let mut now = vec![(Sound::Error, 0), (Sound::Error, 0)];
        mix(&mut o, &mut now, &all, 1.0);
        assert!(o.iter().all(|x| (26214..32767).contains(x)), "bent, not cut: {o:?}");
        mix(&mut o, &mut now, &all, 0.0);
        assert_eq!(o, [0; 6]);
    }
    /// The monkey goes from ear to ear first, and its echo is heard to the end.
    #[test]
    fn the_monkey_is_wide_and_plays_to_the_end() {
        let all = unpack(include_bytes!("../assets/sounds.bin")).unwrap();
        let (d, mut now, mut got) = (&all["monkey"], vec![(Sound::Monkey, 0)], vec![]);
        while !now.is_empty() {
            let mut b = [0i16; BLOCK * 2];
            mix(&mut b, &mut now, &all, 1.0);
            got.extend(b.chunks_exact(2).map(|x| [x[0], x[1]]));
        }
        assert!((d.len()..d.len() + BLOCK).contains(&got.len()));
        let loud = |from: f32, to: f32, ear: usize| got[(from * RATE as f32) as usize..(to * RATE as f32) as usize].iter().map(|x| x[ear].unsigned_abs()).max().unwrap();
        for (from, to, ear) in [(0.5, 0.66, 0), (0.74, 0.9, 1), (0.95, 1.13, 0), (1.19, 1.36, 1), (1.48, 1.65, 0), (1.76, 1.93, 1), (2.85, 3.05, 0)] {
            assert!(loud(from, to, ear) > 3000 && loud(from, to, 1 - ear) == 0, "{from}");
        }
        assert!(loud(10.5, 11.5, 0) > 50 && loud(10.5, 11.5, 1) > 50);
    }
    #[test]
    fn the_most_important_sound_is_picked() {
        assert_eq!(pick(0, false, false), None);
        assert_eq!(pick(0, true, false), Some(Sound::Click));
        assert_eq!(pick(Sound::Page as u8, true, false), Some(Sound::Page));
        assert_eq!(pick(Sound::Play as u8, true, true), None);
        assert_eq!(pick(Sound::Done as u8, false, true), Some(Sound::Done));
    }
    #[test]
    fn the_slider_follows_a_curve() {
        assert_eq!((gain(false, 80.0), gain(true, 50.0), gain(true, 900.0)), (0.0, 0.25, 1.0));
    }
}
