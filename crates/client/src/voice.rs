//! Voice chat on the client, CoD2 1.3's and CoD4 1.7's
//! (docs/research/cod2-voice.md, cod4-voice.md): push to talk on `+talk`,
//! the microphone at the game's rate (CoD2 8192 Hz, CoD4 8000) through
//! Speex narrowband, the frames batched out of band to the server, and the
//! server's relayed frames decoded and played, one stream a talker.
//!
//! [`VoiceLink`] is the session's half (no audio): what was heard and
//! when, who is talking, and the outgoing batch on `CL_VoiceTransmit`'s
//! clock. [`VoiceChat`] is the app's: the codec, the microphone and the
//! playback. Speex is opened at run time (`libspeex`), so a build without
//! it still joins and relays; it then neither sends nor plays.

#![allow(unsafe_code)]

use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void};
use std::sync::{Arc, Mutex};
use vcod_common::fguard;

use vcod_common::net::voice::{self as wire, FRAME_SAMPLES, Talked};

/// Whether the talk key can send anything, as its last press found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceState {
    #[default]
    Ready,
    /// No libspeex on this machine.
    NoCodec,
    /// No input device opened.
    NoInput,
}

impl VoiceState {
    /// What the player reads when he talks and nobody hears him.
    fn why(self) -> Option<&'static str> {
        match self {
            VoiceState::Ready => None,
            VoiceState::NoCodec => {
                Some("Voice chat needs libspeex. docs/usage.md says how to install it.")
            }
            VoiceState::NoInput => {
                Some("No microphone found. Plug one in, then press the talk key again.")
            }
        }
    }
}

/// The session's voice state.
pub struct VoiceLink {
    /// `cl_voice` (default 1): off, nothing heard is kept.
    pub enabled: bool,
    /// Frames encoded since the last batch went (`cl_voiceCommunication`).
    outgoing: Vec<Vec<u8>>,
    /// `voicePacketLastTransmit`, session ms.
    last_transmit: f64,
    /// `s_clientTalkTime`: when each client's last frame came.
    talk_at: [Option<f64>; 64],
    /// Frames heard and not yet played.
    heard: Talked,
    /// CoD4's `CL_VoiceTransmit` restarts its clock with nothing to send;
    /// CoD2's (Mac 0x147a9e) only when it sends ([`Self::due`]).
    idle_restarts_clock: bool,
    /// Our own talk icon shows only while this is `Ready`.
    pub state: VoiceState,
}

impl Default for VoiceLink {
    /// CoD4's.
    fn default() -> Self {
        VoiceLink {
            enabled: true,
            outgoing: Vec::new(),
            last_transmit: f64::NEG_INFINITY,
            talk_at: [None; 64],
            heard: Vec::new(),
            idle_restarts_clock: true,
            state: VoiceState::Ready,
        }
    }
}

impl VoiceLink {
    /// `CL_VoicePacket`: each frame of an unmuted talker, with `cl_voice`
    /// on, stamps the talker (`Voice_IncomingVoiceData`) and waits to be
    /// played.
    pub fn hear(&mut self, packets: Talked, now_ms: f64, muted: impl Fn(u32) -> bool) {
        for (talker, f) in packets {
            if muted(u32::from(talker)) || !self.enabled {
                continue;
            }
            self.talk_at[talker as usize] = Some(now_ms);
            self.heard.push((talker, f));
        }
    }

    /// `Client_SendVoiceData`: one encoded frame on the batch.
    pub fn queue(&mut self, frame: Vec<u8>) {
        if (1..wire::MAX_PACKET).contains(&frame.len()) {
            self.outgoing.push(frame);
        }
    }

    /// CoD2's link: [`Self::due`] keeps its clock while nothing waits.
    pub fn cod2() -> Self {
        VoiceLink {
            idle_restarts_clock: false,
            ..Self::default()
        }
    }

    /// `CL_VoiceTransmit`: 200 ms past the last transmit, or ten frames
    /// waiting, sends what waits (if anything) and restarts the clock. On
    /// CoD4 (`iw3mp.exe` 0x46c780) an empty batch restarts it too, so a
    /// first frame waits out the rest of 200 ms; on CoD2 (Mac 0x147a9e,
    /// `Client_SendVoiceData` 0x14a868) it does not, and a first frame
    /// after a silence goes at once.
    pub fn due(&mut self, now_ms: f64) -> Option<Vec<Vec<u8>>> {
        if now_ms - self.last_transmit < f64::from(wire::TRANSMIT_MS)
            && self.outgoing.len() < wire::TRANSMIT_PACKETS
        {
            return None;
        }
        if self.outgoing.is_empty() && !self.idle_restarts_clock {
            return None;
        }
        self.last_transmit = now_ms;
        (!self.outgoing.is_empty()).then(|| std::mem::take(&mut self.outgoing))
    }

    pub fn take_heard(&mut self) -> Talked {
        std::mem::take(&mut self.heard)
    }

    /// `Voice_IsClientTalking`: a frame in the last 300 ms.
    pub fn talking(&self, client: u32, now_ms: f64) -> bool {
        self.talk_at
            .get(client as usize)
            .copied()
            .flatten()
            .is_some_and(|t| now_ms - t < f64::from(wire::TALKING_MS))
    }

    /// The talking clients by number but `own` (CoD4's
    /// `UI_GetTalkerClientNum`); CoD2's talker list skips nobody
    /// (`UI_OwnerDraw` 267..270, Mac 0x1536b2), so it passes none.
    pub fn talkers(&self, own: Option<u32>, now_ms: f64) -> Vec<u32> {
        (0..64)
            .filter(|&c| Some(c) != own && self.talking(c, now_ms))
            .collect()
    }
}

/// `CL_IsPlayerTalking` for the local client: the talk key, when the
/// server's `sv_voice` or our `cl_voice` is on. vcod's own: not while
/// `state` says that nothing goes out.
pub fn own_talking(talk_held: bool, sv_voice: bool, cl_voice: bool, state: VoiceState) -> bool {
    talk_held && (sv_voice || cl_voice) && state == VoiceState::Ready
}

/// CoD2's `UI_AMITALKING` (owner draw 266, `UI_OwnerDraw` Mac 0x1536b2):
/// the talk key held with the server's `sv_voice` and our `cl_voice` both
/// on; `state` as in [`own_talking`].
pub fn cod2_own_talking(
    talk_held: bool,
    sv_voice: bool,
    cl_voice: bool,
    state: VoiceState,
) -> bool {
    talk_held && sv_voice && cl_voice && state == VoiceState::Ready
}

/// `Voice_SendVoiceData` (CoD4 0x46c850, CoD2 Mac 0x147ae8) with the talk
/// key's test from `Record_QueueAudioDataForEncoding`: frames are encoded
/// only while the key is held, in the world, with `sv_voice`, `cl_voice`
/// and a `rate` of 5000 or more.
pub fn may_send(talk_held: bool, active: bool, sv_voice: bool, cl_voice: bool, rate: i32) -> bool {
    talk_held && active && sv_voice && cl_voice && rate >= 5000
}

// ---- Speex, opened at run time ------------------------------------------

#[repr(C)]
struct SpeexBits {
    chars: *mut c_char,
    nb_bits: c_int,
    char_ptr: c_int,
    bit_ptr: c_int,
    owner: c_int,
    overflow: c_int,
    buf_size: c_int,
    reserved1: c_int,
    reserved2: *mut c_void,
}

const SPEEX_SET_ENH: c_int = 0;
const SPEEX_GET_FRAME_SIZE: c_int = 3;
const SPEEX_SET_QUALITY: c_int = 4;
#[cfg(test)]
const SPEEX_GET_BITRATE: c_int = 19;
const SPEEX_SET_SAMPLING_RATE: c_int = 24;
const SPEEX_SET_VAD: c_int = 30;
const SPEEX_SET_DTX: c_int = 34;
const SPEEX_MODEID_NB: c_int = 0;

type ModeFn = unsafe extern "C" fn(c_int) -> *const c_void;
type InitFn = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type CtlFn = unsafe extern "C" fn(*mut c_void, c_int, *mut c_void) -> c_int;
type FreeFn = unsafe extern "C" fn(*mut c_void);
type BitsFn = unsafe extern "C" fn(*mut SpeexBits);
type EncodeFn = unsafe extern "C" fn(*mut c_void, *mut i16, *mut SpeexBits) -> c_int;
type WriteFn = unsafe extern "C" fn(*mut SpeexBits, *mut c_char, c_int) -> c_int;
type ReadFn = unsafe extern "C" fn(*mut SpeexBits, *const c_char, c_int);
type DecodeFn = unsafe extern "C" fn(*mut c_void, *mut SpeexBits, *mut i16) -> c_int;

/// One encoder and one decoder, as retail keeps one of each
/// (`g_encoder`, `g_decoder`): narrowband at the game's rate, the encoder
/// with VAD and DTX, the decoder with the perceptual enhancer
/// (`Encode_SetOptions` CoD4 0x4ec9c0, CoD2 Mac 0x1eab70; `Decode_Init`
/// CoD4 0x4ec880, CoD2 Mac 0x1ea9e0).
pub struct Speex {
    enc: *mut c_void,
    dec: *mut c_void,
    enc_bits: Box<SpeexBits>,
    dec_bits: Box<SpeexBits>,
    quality: i32,
    ctl_enc: CtlFn,
    encode: EncodeFn,
    write: WriteFn,
    reset: BitsFn,
    read: ReadFn,
    decode: DecodeFn,
    free_enc: FreeFn,
    free_dec: FreeFn,
    free_bits: BitsFn,
    // Last, so the functions above outlive nothing they point into.
    _lib: libloading::Library,
}

/// The names `libspeex` is opened by. `dlopen` searches no working
/// directory for a bare name on Linux; macOS's does, so its are absolute
/// (Homebrew's and the system's), and Windows loads beside `vcod.exe` and
/// from System32 only ([`load_speex`]).
#[cfg(target_os = "macos")]
const SPEEX_LIBS: &[&str] = &[
    "/opt/homebrew/lib/libspeex.1.dylib",
    "/usr/local/lib/libspeex.1.dylib",
    "/usr/lib/libspeex.1.dylib",
];
#[cfg(windows)]
const SPEEX_LIBS: &[&str] = &["libspeex-1.dll", "libspeex.dll", "speex.dll"];
#[cfg(not(any(windows, target_os = "macos")))]
const SPEEX_LIBS: &[&str] = &["libspeex.so.1", "libspeex.so"];

/// Opens `name`; on Windows with the search held to the application's
/// directory and System32, so neither the working directory nor `PATH`
/// supplies it.
///
/// # Safety
/// Loading runs the library's initialisers.
unsafe fn load_speex(name: &str) -> Option<libloading::Library> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
        };
        let flags = LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        // SAFETY: the caller's.
        unsafe { Library::load_with_flags(name, flags) }
            .ok()
            .map(Into::into)
    }
    #[cfg(not(windows))]
    {
        // SAFETY: the caller's.
        unsafe { libloading::Library::new(name) }.ok()
    }
}

impl Speex {
    /// The system's `libspeex` at `rate` (`SPEEX_SET_SAMPLING_RATE`, which
    /// sets the bit rate it reports, not the frame), else `None`.
    pub fn open(rate: u32) -> Option<Speex> {
        // SAFETY: loading libspeex runs no initialisers beyond libc's.
        let lib = SPEEX_LIBS.iter().find_map(|n| unsafe { load_speex(n) })?;
        // SAFETY: every symbol is looked up by its libspeex 1.2 name and
        // typed after `speex.h`; the library stays loaded in `_lib`.
        unsafe {
            fn sym<T: Copy>(lib: &libloading::Library, n: &std::ffi::CStr) -> Option<T> {
                // SAFETY: the caller types `T` after the symbol.
                unsafe { lib.get::<T>(n).ok().map(|s| *s) }
            }
            // Every symbol first, so a missing one leaks no codec state.
            let mode: ModeFn = sym(&lib, c"speex_lib_get_mode")?;
            let enc_init: InitFn = sym(&lib, c"speex_encoder_init")?;
            let dec_init: InitFn = sym(&lib, c"speex_decoder_init")?;
            let ctl_enc: CtlFn = sym(&lib, c"speex_encoder_ctl")?;
            let ctl_dec: CtlFn = sym(&lib, c"speex_decoder_ctl")?;
            let bits_init: BitsFn = sym(&lib, c"speex_bits_init")?;
            let encode: EncodeFn = sym(&lib, c"speex_encode_int")?;
            let write: WriteFn = sym(&lib, c"speex_bits_write")?;
            let reset: BitsFn = sym(&lib, c"speex_bits_reset")?;
            let read: ReadFn = sym(&lib, c"speex_bits_read_from")?;
            let decode: DecodeFn = sym(&lib, c"speex_decode_int")?;
            let free_enc: FreeFn = sym(&lib, c"speex_encoder_destroy")?;
            let free_dec: FreeFn = sym(&lib, c"speex_decoder_destroy")?;
            let free_bits: BitsFn = sym(&lib, c"speex_bits_destroy")?;
            let nb = mode(SPEEX_MODEID_NB);
            if nb.is_null() {
                return None;
            }
            let enc = enc_init(nb);
            let dec = dec_init(nb);
            if enc.is_null() || dec.is_null() {
                if !enc.is_null() {
                    free_enc(enc);
                }
                if !dec.is_null() {
                    free_dec(dec);
                }
                return None;
            }
            let mut speex = Speex {
                enc,
                dec,
                enc_bits: Box::new(std::mem::zeroed()),
                dec_bits: Box::new(std::mem::zeroed()),
                quality: wire::DEFAULT_QUALITY,
                ctl_enc,
                encode,
                write,
                reset,
                read,
                decode,
                free_enc,
                free_dec,
                free_bits,
                _lib: lib,
            };
            // From here a `None` drops `speex`, which frees all four.
            bits_init(&mut *speex.enc_bits);
            bits_init(&mut *speex.dec_bits);
            let set = |ctl: CtlFn, st, req, mut v: c_int| ctl(st, req, (&raw mut v).cast());
            let rate = rate as c_int;
            set(ctl_enc, enc, SPEEX_SET_SAMPLING_RATE, rate);
            set(ctl_enc, enc, SPEEX_SET_QUALITY, wire::DEFAULT_QUALITY);
            set(ctl_enc, enc, SPEEX_SET_VAD, 1);
            set(ctl_enc, enc, SPEEX_SET_DTX, 1);
            set(ctl_dec, dec, SPEEX_SET_ENH, 1);
            set(ctl_dec, dec, SPEEX_SET_SAMPLING_RATE, rate);
            let frame = |ctl: CtlFn, st| {
                let mut n: c_int = 0;
                ctl(st, SPEEX_GET_FRAME_SIZE, (&raw mut n).cast());
                n as usize
            };
            if frame(ctl_enc, enc) != FRAME_SAMPLES || frame(ctl_dec, dec) != FRAME_SAMPLES {
                return None;
            }
            Some(speex)
        }
    }

    /// `Encode_Sample`: one 160-sample frame at `quality`
    /// (`sv_voiceQuality`, set when it changed), its bytes; empty when
    /// DTX sent nothing.
    pub fn encode(&mut self, pcm: &[i16; FRAME_SAMPLES], quality: i32) -> Vec<u8> {
        let mut buf = [0u8; wire::MAX_PACKET];
        let mut pcm = *pcm;
        // SAFETY: the states and bits live as long as `self`; the buffers
        // are the sizes passed.
        unsafe {
            if quality != self.quality {
                self.quality = quality;
                let mut q = quality;
                (self.ctl_enc)(self.enc, SPEEX_SET_QUALITY, (&raw mut q).cast());
            }
            (self.reset)(&mut *self.enc_bits);
            (self.encode)(self.enc, pcm.as_mut_ptr(), &mut *self.enc_bits);
            let n = (self.write)(
                &mut *self.enc_bits,
                buf.as_mut_ptr().cast(),
                (wire::MAX_PACKET - 1) as c_int,
            );
            buf[..n.clamp(0, wire::MAX_PACKET as c_int - 1) as usize].to_vec()
        }
    }

    /// The encoder's bit rate at its current quality, bits a second.
    #[cfg(test)]
    pub fn bitrate(&mut self) -> i32 {
        let mut b: c_int = 0;
        // SAFETY: as in `encode`.
        unsafe { (self.ctl_enc)(self.enc, SPEEX_GET_BITRATE, (&raw mut b).cast()) };
        b
    }

    /// `Voice_IncomingVoiceData` / `Decode_Sample`: one decode per
    /// packet's first 160 bytes (retail reads the packet in
    /// `g_frame_size` byte chunks, each one frame), 160 samples a frame;
    /// a bad frame decodes to nothing.
    pub fn decode(&mut self, packet: &[u8]) -> Vec<i16> {
        let mut out = Vec::new();
        for chunk in packet.chunks(FRAME_SAMPLES) {
            let mut pcm = [0i16; FRAME_SAMPLES];
            // SAFETY: as in `encode`.
            let bad = unsafe {
                (self.read)(
                    &mut *self.dec_bits,
                    chunk.as_ptr().cast(),
                    chunk.len() as c_int,
                );
                (self.decode)(self.dec, &mut *self.dec_bits, pcm.as_mut_ptr())
            };
            if bad == 0 {
                out.extend_from_slice(&pcm);
            }
        }
        out
    }
}

impl Drop for Speex {
    fn drop(&mut self) {
        // SAFETY: each was made in `open` and is freed once.
        unsafe {
            (self.free_enc)(self.enc);
            (self.free_dec)(self.dec);
            (self.free_bits)(&mut *self.enc_bits);
            (self.free_bits)(&mut *self.dec_bits);
        }
    }
}

// ---- the microphone ------------------------------------------------------

/// Mono samples at the codec's rate from wherever they come.
pub trait VoiceInput {
    /// Everything captured since the last call.
    fn take(&mut self) -> Vec<i16>;
    /// Whether the talk key is down: a device input records only then, so
    /// the desktop's microphone indicator goes out between talks.
    fn set_active(&mut self, _on: bool) {}
}

/// A 440 Hz tone at `rate`, `ms` of it per call's worth of wall time: the
/// synthetic microphone (`VCOD_VOICE_INPUT=tone`) and the live tests'.
pub struct Tone {
    rate: u32,
    phase: f64,
    last: Option<std::time::Instant>,
}

impl Tone {
    pub fn new(rate: u32) -> Tone {
        Tone {
            rate,
            phase: 0.0,
            last: None,
        }
    }

    /// `n` samples of the tone.
    pub fn samples(&mut self, n: usize) -> Vec<i16> {
        (0..n)
            .map(|_| {
                self.phase += 440.0 / f64::from(self.rate);
                ((self.phase * std::f64::consts::TAU).sin() * 8000.0) as i16
            })
            .collect()
    }
}

impl VoiceInput for Tone {
    fn take(&mut self) -> Vec<i16> {
        let now = std::time::Instant::now();
        let ms = self
            .last
            .map_or(0.0, |t| now.duration_since(t).as_secs_f64() * 1000.0);
        self.last = Some(now);
        self.samples((ms * f64::from(self.rate) / 1000.0) as usize)
    }
}

/// The default input device through cpal, mixed to mono and taken down
/// to the codec's rate by averaging (retail records at it itself,
/// `DSOUNDRecord_Init`: CoD4 8000 Hz, CoD2 8192).
pub struct Mic {
    stream: cpal::Stream,
    buf: Arc<Mutex<VecDeque<i16>>>,
    rate: u32,
}

impl Mic {
    pub fn open(rate: u32) -> Option<Mic> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let dev = cpal::default_host().default_input_device()?;
        let cfg = dev.default_input_config().ok()?;
        let channels = usize::from(cfg.channels()).max(1);
        let step = f64::from(cfg.sample_rate()) / f64::from(rate);
        // Room for the second kept and a callback past it, so the
        // callback's extend never grows the buffer.
        let buf = Arc::new(Mutex::new(VecDeque::with_capacity(2 * rate as usize)));
        let down = Downsample::new(channels, step, rate);
        let sink = buf.clone();
        use cpal::SampleFormat as F;
        let stream = match cfg.sample_format() {
            F::I8 => capture::<i8>(&dev, cfg.config(), down, sink),
            F::I16 => capture::<i16>(&dev, cfg.config(), down, sink),
            F::I24 => capture::<cpal::I24>(&dev, cfg.config(), down, sink),
            F::I32 => capture::<i32>(&dev, cfg.config(), down, sink),
            F::U8 => capture::<u8>(&dev, cfg.config(), down, sink),
            F::U16 => capture::<u16>(&dev, cfg.config(), down, sink),
            F::U24 => capture::<cpal::U24>(&dev, cfg.config(), down, sink),
            F::U32 => capture::<u32>(&dev, cfg.config(), down, sink),
            F::F32 => capture::<f32>(&dev, cfg.config(), down, sink),
            F::F64 => capture::<f64>(&dev, cfg.config(), down, sink),
            f => {
                log::warn!("voice: microphone format {f:?} not read");
                return None;
            }
        }
        .ok()?;
        stream.play().ok()?;
        Some(Mic { stream, buf, rate })
    }
}

/// `dev`'s samples of format `T` through `down` into `sink`.
fn capture<T: cpal::SizedSample>(
    dev: &cpal::Device,
    cfg: cpal::StreamConfig,
    mut down: Downsample,
    sink: Arc<Mutex<VecDeque<i16>>>,
) -> Result<cpal::Stream, cpal::Error>
where
    f32: cpal::FromSample<T>,
{
    use cpal::traits::DeviceTrait;
    dev.build_input_stream(
        cfg,
        move |d: &[T], _: &_| down.push(d.iter().map(|&s| cpal::Sample::from_sample(s)), &sink),
        |e| log::warn!("voice: microphone: {e}"),
        None,
    )
}

impl VoiceInput for Mic {
    fn take(&mut self) -> Vec<i16> {
        // Allocated before the lock, so the capture callback never waits on
        // an allocation; the buffer holds at most two seconds.
        let mut out = Vec::with_capacity(2 * self.rate as usize);
        if let Ok(mut b) = self.buf.lock() {
            out.extend(b.drain(..));
        }
        out
    }

    fn set_active(&mut self, on: bool) {
        use cpal::traits::StreamTrait;
        let r = if on {
            self.stream.play()
        } else {
            self.stream.pause()
        };
        if let Err(e) = r {
            log::debug!("voice: microphone play/pause: {e}");
        }
    }
}

/// Interleaved device samples to mono at `rate`.
struct Downsample {
    channels: usize,
    step: f64,
    rate: u32,
    acc: f64,
    sum: f32,
    n: u32,
    pos: f64,
    /// One callback's samples, kept so a callback allocates only while it
    /// grows.
    out: Vec<i16>,
}

impl Downsample {
    fn new(channels: usize, step: f64, rate: u32) -> Self {
        Downsample {
            channels,
            step,
            rate,
            acc: 0.0,
            sum: 0.0,
            n: 0,
            pos: 0.0,
            out: Vec::new(),
        }
    }

    fn push(&mut self, data: impl Iterator<Item = f32>, sink: &Mutex<VecDeque<i16>>) {
        self.out.clear();
        let mut frame = 0.0;
        for (i, s) in data.enumerate() {
            frame += s;
            if (i + 1) % self.channels != 0 {
                continue;
            }
            self.sum += frame / self.channels as f32;
            frame = 0.0;
            self.n += 1;
            self.pos += 1.0;
            if self.pos >= self.step + self.acc {
                self.acc += self.step - self.pos;
                self.pos = 0.0;
                let v = self.sum / self.n as f32;
                self.out
                    .push((fguard::clamp(v, -1.0, 1.0) * 32767.0) as i16);
                self.sum = 0.0;
                self.n = 0;
            }
        }
        if let Ok(mut b) = sink.lock() {
            b.extend(self.out.iter().copied());
            // A second at most: the rest is stale.
            let over = b.len().saturating_sub(self.rate as usize);
            b.drain(..over);
        }
    }
}

// ---- playback ------------------------------------------------------------

/// A talker's decoded samples, which a [`VoiceStream`] plays.
type Ring = Arc<Mutex<VecDeque<f32>>>;

/// A kira sound that plays a talker's ring at the codec's rate, silent
/// while it is empty, finished once its [`VoiceChat`] is gone. Retail plays each talker on a
/// sample of its own at full volume (`DSound_NewSample`, CoD2 Mac
/// 0x1f888e: volume 255 of 255, pan 128).
struct VoiceStream {
    ring: Ring,
    rate: u32,
    pos: f64,
    last: f32,
    next: f32,
}

impl kira::sound::Sound for VoiceStream {
    fn process(&mut self, out: &mut [kira::Frame], dt: f64, _: &kira::info::Info) {
        // The audio thread never waits on the window's thread: a ring held
        // there holds this buffer at the last sample.
        let mut ring = match self.ring.try_lock() {
            Ok(r) => r,
            Err(std::sync::TryLockError::WouldBlock) => {
                let s = self.next;
                out.fill(kira::Frame { left: s, right: s });
                return;
            }
            Err(std::sync::TryLockError::Poisoned(_)) => return,
        };
        for f in out {
            self.pos += dt * f64::from(self.rate);
            while self.pos >= 1.0 {
                self.pos -= 1.0;
                self.last = self.next;
                self.next = ring.pop_front().unwrap_or(0.0);
            }
            let s = self.last + (self.next - self.last) * self.pos as f32;
            *f = kira::Frame { left: s, right: s };
        }
    }

    fn finished(&self) -> bool {
        // The VoiceChat holds the only other handle.
        Arc::strong_count(&self.ring) == 1
    }
}

struct VoiceStreamData(Ring, u32);

impl kira::sound::SoundData for VoiceStreamData {
    type Error = ();
    type Handle = ();

    fn into_sound(self) -> Result<(Box<dyn kira::sound::Sound>, ()), ()> {
        Ok((
            Box::new(VoiceStream {
                ring: self.0,
                rate: self.1,
                pos: 0.0,
                last: 0.0,
                next: 0.0,
            }),
            (),
        ))
    }
}

/// What one frame of [`VoiceChat`] needs off the session.
pub struct VoiceFrame {
    /// The talk key and whether frames may go ([`may_send`]).
    pub sending: bool,
    /// `sv_voiceQuality` off the systeminfo.
    pub quality: i32,
    /// The microphone's level and scaler ([`mic_gain`]).
    pub mic: MicGain,
    /// The directory `voice.wav` appends to while `winvoice_save_voice` is
    /// on ([`append_voice`]).
    pub save: Option<std::path::PathBuf>,
}

/// `winvoice_save_voice`: the frame a heard packet decoded to, appended as
/// raw little-endian 16-bit mono samples (no header) to `voice.wav` in
/// `dir`, which `Voice_IncomingVoiceData` does with `fopen("voice.wav",
/// "ab")` in the working directory (cod4-voice.md 4.1).
pub fn append_voice(dir: &std::path::Path, pcm: &[i16]) -> std::io::Result<()> {
    use std::io::Write;
    let Some(path) = vcod_common::game_dir::confined(dir, "voice.wav") else {
        return Ok(());
    };
    let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&bytes)
}

/// What the capture does to each sample: the recording volume, then the
/// scaler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MicGain {
    pub level: f32,
    pub scaler: f32,
}

impl Default for MicGain {
    fn default() -> Self {
        MicGain {
            level: 1.0,
            scaler: 1.0,
        }
    }
}

impl MicGain {
    /// One captured sample. The level stands in for the Windows mixer's
    /// recording volume, which vcod does not touch; the scaler is
    /// `Record_QueueAudioDataForEncoding`'s (`iw3mp.exe` 0x4ed14a):
    /// `(short)ftol(sample * scaler)`, wrapping past 16 bits.
    pub fn apply(self, sample: i16) -> i16 {
        let s = (f32::from(sample) * self.level) as i16;
        (f32::from(s) * self.scaler) as i32 as i16
    }
}

/// [`mic_gain`] off the shell's dvars, their defaults while unregistered.
pub fn shell_mic_gain(shell: &crate::console::shell::Shell) -> MicGain {
    let read = |name, default| {
        shell
            .cvar(name)
            .map_or(default, |v| v.trim().parse().unwrap_or(0.0))
    };
    mic_gain(
        read("winvoice_mic_reclevel", 65535.0),
        read("winvoice_mic_scaler", 1.0),
    )
}

/// `winvoice_mic_reclevel` and `winvoice_mic_scaler` as the capture reads
/// them. 1.3 and 1.7 hand the level, truncated to 16 bits, to the mixer's
/// `Mic` recording line (`CoD2MP_s.exe` 0x4b96a0, `iw3mp.exe` 0x57b1d0);
/// vcod scales by it over 65535 instead. The scaler holds 0.5 below 0.5
/// and at most 1.5 (`Voice_GetLocalVoiceData`, `iw3mp.exe` 0x57aedb).
pub fn mic_gain(reclevel: f32, scaler: f32) -> MicGain {
    let level = f32::from(reclevel as i32 as u16) / 65535.0;
    let scaler = if scaler < 0.5 { 0.5 } else { scaler.min(1.5) };
    MicGain { level, scaler }
}

/// One session frame of voice: `chat`, started at `sample_rate` on first
/// use, sends while `sending` ([`may_send`]) at `quality` and plays what
/// `link` heard. Each game reads its own settings. A line for the player
/// when his voice cannot go out ([`VoiceChat::frame`]).
pub fn step(
    chat: &mut Option<VoiceChat>,
    sample_rate: u32,
    link: &mut VoiceLink,
    sending: bool,
    quality: i32,
    shell: &crate::console::shell::Shell,
    audio: &mut crate::audio::AudioSystem,
    save_dir: Option<&std::path::Path>,
) -> Option<&'static str> {
    let f = VoiceFrame {
        sending,
        quality,
        mic: shell_mic_gain(shell),
        save: save_dir
            .filter(|_| shell.cvar_f32("winvoice_save_voice") != 0.0)
            .map(std::path::Path::to_path_buf),
    };
    chat.get_or_insert_with(|| VoiceChat::new(sample_rate))
        .frame(link, &f, Some(audio))
}

/// The app's voice: the codec, the input and a stream a talker.
pub struct VoiceChat {
    /// The game's codec rate (`vcod_cod2::net::voice::SAMPLE_RATE`,
    /// `vcod_cod4::net::voice::SAMPLE_RATE`).
    rate: u32,
    /// The codec, opened the first time a frame is sent or heard; `None`
    /// before, `Some(None)` without libspeex.
    speex: Option<Option<Speex>>,
    /// Opened on a press of the talk key; with no device the next press
    /// looks again.
    input: Option<Box<dyn VoiceInput>>,
    /// The failures the player has read about, each once.
    told: Vec<VoiceState>,
    /// Captured samples not yet a whole frame.
    pending: Vec<i16>,
    /// The input is recording: the talk key was down last frame.
    talking: bool,
    streams: [Option<Ring>; 64],
    /// Frames sent and heard, for the debug overlay.
    pub sent: u64,
    pub played: u64,
}

impl VoiceChat {
    /// Speex at `rate`, opened when voice is first sent or heard, so a
    /// server or a player with voice off never loads it; the input opens
    /// on the first talk.
    pub fn new(rate: u32) -> VoiceChat {
        VoiceChat {
            speex: None,
            ..VoiceChat::with(rate, None, None)
        }
    }

    pub fn with(rate: u32, speex: Option<Speex>, input: Option<Box<dyn VoiceInput>>) -> VoiceChat {
        VoiceChat {
            rate,
            speex: Some(speex),
            input,
            told: Vec::new(),
            pending: Vec::new(),
            talking: false,
            streams: std::array::from_fn(|_| None),
            sent: 0,
            played: 0,
        }
    }

    /// The talk key's frames onto `link` while sending, and the heard
    /// frames decoded onto their talkers' streams, each started on
    /// `audio` when it first speaks. What to tell the player the first time
    /// he talks with no codec or no microphone.
    pub fn frame(
        &mut self,
        link: &mut VoiceLink,
        f: &VoiceFrame,
        audio: Option<&mut crate::audio::AudioSystem>,
    ) -> Option<&'static str> {
        if f.sending {
            link.state = self.send(link, f);
        } else {
            // Not talking: the input stops, and what it caught is dropped.
            if let Some(i) = self.input.as_mut() {
                if self.talking {
                    i.set_active(false);
                }
                i.take();
            }
            self.talking = false;
            self.pending.clear();
        }
        self.play(link, f, audio);
        if !f.sending || self.told.contains(&link.state) {
            return None;
        }
        let why = link.state.why()?;
        self.told.push(link.state);
        Some(why)
    }

    /// The input's samples encoded onto `link`.
    fn send(&mut self, link: &mut VoiceLink, f: &VoiceFrame) -> VoiceState {
        let rate = self.rate;
        let pressed = !std::mem::replace(&mut self.talking, true);
        let Some(speex) = codec(&mut self.speex, rate) else {
            return VoiceState::NoCodec;
        };
        if pressed && self.input.is_none() {
            self.input = match std::env::var("VCOD_VOICE_INPUT") {
                Ok(v) if v == "tone" => Some(Box::new(Tone::new(rate))),
                _ => Mic::open(rate).map(|m| Box::new(m) as Box<dyn VoiceInput>),
            };
        }
        let Some(input) = self.input.as_mut() else {
            return VoiceState::NoInput;
        };
        if pressed {
            input.set_active(true);
        }
        self.pending
            .extend(input.take().into_iter().map(|x| f.mic.apply(x)));
        while self.pending.len() >= FRAME_SAMPLES {
            let pcm: [i16; FRAME_SAMPLES] = self.pending[..FRAME_SAMPLES].try_into().unwrap();
            self.pending.drain(..FRAME_SAMPLES);
            let bytes = speex.encode(&pcm, f.quality);
            if !bytes.is_empty() {
                link.queue(bytes);
                self.sent += 1;
            }
        }
        VoiceState::Ready
    }

    /// What `link` heard onto the talkers' streams.
    fn play(
        &mut self,
        link: &mut VoiceLink,
        f: &VoiceFrame,
        mut audio: Option<&mut crate::audio::AudioSystem>,
    ) {
        let rate = self.rate;
        let heard = link.take_heard();
        if heard.is_empty() {
            return;
        }
        let Some(speex) = codec(&mut self.speex, rate) else {
            return;
        };
        for (talker, packet) in heard {
            let pcm = speex.decode(&packet);
            self.played += 1;
            if let Some(dir) = &f.save
                && let Err(e) = append_voice(dir, &pcm)
            {
                log::debug!("voice: voice.wav: {e}");
            }
            let slot = &mut self.streams[talker as usize];
            let ring = stream(slot, rate, audio.as_deref_mut());
            if let Ok(mut q) = ring.lock() {
                q.extend(pcm.iter().map(|&s| f32::from(s) / 32768.0));
                let over = q.len().saturating_sub(self.rate as usize / 2);
                q.drain(..over);
            }
        }
    }
}

/// The talker's stream in `slot`, started on `audio` when there is none or
/// when the mixer let go of it with its output device.
fn stream(
    slot: &mut Option<Ring>,
    rate: u32,
    audio: Option<&mut crate::audio::AudioSystem>,
) -> Ring {
    let playing = |r: &&Ring| Arc::strong_count(r) > 1;
    if let Some(r) = slot.as_ref().filter(playing) {
        return r.clone();
    }
    // The half second kept and a frame past it, so `VoiceChat::frame`'s
    // extend never grows the ring under its lock.
    let room = rate as usize / 2 + FRAME_SAMPLES;
    let r: Ring = Arc::new(Mutex::new(VecDeque::with_capacity(room)));
    if let Some(a) = audio {
        a.play_custom(VoiceStreamData(r.clone(), rate));
    }
    slot.insert(r).clone()
}

/// The codec in `slot`, opened at `rate` on first use.
fn codec(slot: &mut Option<Option<Speex>>, rate: u32) -> Option<&mut Speex> {
    slot.get_or_insert_with(|| {
        let s = Speex::open(rate);
        if s.is_none() {
            log::info!("voice: no libspeex; voice chat neither sends nor plays");
        }
        s
    })
    .as_mut()
}

#[cfg(test)]
mod tests {
    use super::*;

    const COD4_RATE: u32 = vcod_cod4::net::voice::SAMPLE_RATE;
    const COD2_RATE: u32 = vcod_cod2::net::voice::SAMPLE_RATE;

    /// A talker's stream plays while its VoiceChat lives and finishes once
    /// the session that owned it is dropped.
    #[test]
    fn a_talkers_stream_finishes_with_its_voice_chat() {
        use kira::sound::SoundData;
        let mut v = VoiceChat::with(COD4_RATE, None, None);
        let ring: Ring = Arc::new(Mutex::new(VecDeque::new()));
        let (sound, ()) = VoiceStreamData(ring.clone(), COD4_RATE)
            .into_sound()
            .unwrap();
        v.streams[3] = Some(ring);
        assert!(!sound.finished());
        drop(v);
        assert!(sound.finished());
    }

    /// A talker is heard again on the mixer a new output device brings.
    #[test]
    fn a_talkers_stream_starts_again_on_a_new_device() {
        let fs = vcod_common::pk3::Pk3Fs::empty();
        let opts = crate::audio::AudioOpts {
            enabled: false,
            volume: 1.0,
            rate: 0,
        };
        let mut audio = crate::audio::AudioSystem::new(&fs, opts);
        audio.mock_mixer();
        let mut slot = None;
        let first = stream(&mut slot, COD4_RATE, Some(&mut audio));
        let same = stream(&mut slot, COD4_RATE, Some(&mut audio));
        assert!(Arc::ptr_eq(&first, &same));
        drop((first, same));
        audio.restart(&fs, 0);
        let again = stream(&mut slot, COD4_RATE, Some(&mut audio));
        assert_eq!(Arc::strong_count(&again), 3, "the slot, the mixer, here");
    }

    /// A second of device audio comes down to the codec's rate, a
    /// constant level staying constant (TEST-049).
    #[test]
    fn the_downsampler_yields_the_codec_rate() {
        for (device, rate, channels) in [(48000, 8000, 2), (44100, 8192, 1)] {
            let mut d = Downsample::new(channels, f64::from(device) / f64::from(rate), rate);
            let sink = Mutex::new(VecDeque::new());
            // A second in 10 ms callbacks.
            for _ in 0..100 {
                let n = device as usize / 100 * channels;
                d.push(std::iter::repeat_n(0.5, n), &sink);
            }
            let got = sink.lock().unwrap();
            assert!(
                got.len().abs_diff(rate as usize) <= 1,
                "{device}: {}",
                got.len()
            );
            assert!(got.iter().all(|&s| s == 16383), "{device}");
        }
    }

    /// A talker's stream steps its ring at the codec's rate between
    /// samples, plays silence on an empty ring, and holds the last sample
    /// while the window's thread has the ring (TEST-049, PERF-069).
    #[test]
    fn a_talkers_stream_interpolates_its_ring() {
        use kira::sound::SoundData;
        let info = kira::info::MockInfoBuilder::new().build();
        let ring: Ring = Arc::new(Mutex::new(VecDeque::from([1.0, 0.0, 1.0])));
        let (mut sound, ()) = VoiceStreamData(ring.clone(), 4).into_sound().unwrap();
        let mut out = [kira::Frame::ZERO; 6];
        // Half a codec sample a frame, a sample behind: 0, then 1, 0, 1
        // lerped through their midpoints.
        sound.process(&mut out, 0.125, &info);
        let left: Vec<f32> = out.iter().map(|f| f.left).collect();
        assert_eq!(left, [0.0, 0.0, 0.5, 1.0, 0.5, 0.0]);
        assert!(out.iter().all(|f| f.left == f.right));
        let held = ring.lock().unwrap();
        sound.process(&mut out, 0.125, &info);
        assert!(out.iter().all(|f| f.left == 1.0), "held at the last sample");
        drop(held);
        sound.process(&mut out, 0.125, &info);
        assert_eq!(out[5].left, 0.0, "an empty ring runs out to silence");
    }

    /// The codec loads only once a frame is sent or heard: a session with
    /// voice off never opens libspeex (SEC-110).
    #[test]
    fn libspeex_opens_on_the_first_frame_sent_or_heard() {
        let mut v = VoiceChat::new(COD4_RATE);
        let mut link = VoiceLink::default();
        let idle = VoiceFrame {
            sending: false,
            quality: 3,
            mic: MicGain::default(),
            save: None,
        };
        v.frame(&mut link, &idle, None);
        assert!(v.speex.is_none(), "opened with nothing sent or heard");
        link.hear(vec![(1, vec![0; 20])], 0.0, |_| false);
        v.frame(&mut link, &idle, None);
        assert!(v.speex.is_some());
    }

    /// With no codec the talk key says so once and shows no icon, on either
    /// game's test.
    #[test]
    fn a_voice_that_cannot_go_out_is_told_and_shows_no_icon() {
        let mut v = VoiceChat::with(COD4_RATE, None, None);
        let mut link = VoiceLink::default();
        let frame = |sending| VoiceFrame {
            sending,
            quality: 3,
            mic: MicGain::default(),
            save: None,
        };
        assert_eq!(v.frame(&mut link, &frame(false), None), None);
        assert!(own_talking(true, true, true, link.state));
        let why = v.frame(&mut link, &frame(true), None);
        assert_eq!(link.state, VoiceState::NoCodec);
        assert!(why.is_some_and(|w| w.contains("libspeex")), "{why:?}");
        assert!(!own_talking(true, true, true, link.state));
        assert!(!cod2_own_talking(true, true, true, link.state));
        v.frame(&mut link, &frame(false), None);
        assert_eq!(v.frame(&mut link, &frame(true), None), None, "told once");
    }

    /// Each OS's names: macOS's absolute (its `dlopen` searches the working
    /// directory for a bare one), none of another OS's.
    #[test]
    fn libspeex_names_suit_the_os() {
        for n in SPEEX_LIBS {
            assert_eq!(n.ends_with(".dll"), cfg!(windows), "{n}");
            assert_eq!(n.ends_with(".dylib"), cfg!(target_os = "macos"), "{n}");
            if cfg!(target_os = "macos") {
                assert!(n.starts_with('/'), "{n}");
            }
        }
    }

    #[test]
    fn cod4_voice_transmit_batches_on_200_ms_or_ten_frames() {
        let mut l = VoiceLink::default();
        // The first call sends nothing but starts the clock.
        assert_eq!(l.due(0.0), None);
        l.queue(vec![1]);
        assert_eq!(l.due(100.0), None);
        assert_eq!(l.due(200.0), Some(vec![vec![1]]));
        for _ in 0..10 {
            l.queue(vec![2]);
        }
        assert_eq!(l.due(210.0).map(|b| b.len()), Some(10));
        // Empty and oversized frames never go.
        l.queue(Vec::new());
        l.queue(vec![0; 256]);
        assert_eq!(l.due(1000.0), None);
    }

    /// CoD2's clock moves only on a send: the first frame after a silence
    /// goes at once, the next waits out 200 ms or ten frames.
    #[test]
    fn cod2_voice_transmit_keeps_its_clock_while_idle() {
        let mut l = VoiceLink::cod2();
        assert_eq!(l.due(0.0), None);
        assert_eq!(l.due(5000.0), None);
        l.queue(vec![1]);
        assert_eq!(l.due(5001.0), Some(vec![vec![1]]));
        l.queue(vec![2]);
        assert_eq!(l.due(5100.0), None);
        assert_eq!(l.due(5201.0), Some(vec![vec![2]]));
        for _ in 0..10 {
            l.queue(vec![3]);
        }
        assert_eq!(l.due(5202.0).map(|b| b.len()), Some(10));
    }

    /// `winvoice_save_voice` appends raw little-endian samples, no header.
    #[test]
    fn save_voice_appends_raw_samples_to_voice_wav() {
        let dir = tempfile::tempdir().unwrap();
        append_voice(dir.path(), &[1, -2, 0x1234]).unwrap();
        append_voice(dir.path(), &[i16::MIN]).unwrap();
        let bytes = std::fs::read(dir.path().join("voice.wav")).unwrap();
        assert_eq!(bytes, [1, 0, 0xfe, 0xff, 0x34, 0x12, 0x00, 0x80]);
    }

    /// The voice options' level and scaler (cod2-voice.md 4): the scaler
    /// held to 0.5..1.5 and wrapping past 16 bits, the level a fraction of
    /// 65535 truncated to 16 bits.
    #[test]
    fn the_mic_level_and_scaler_scale_each_sample() {
        assert_eq!(mic_gain(65535.0, 1.0), MicGain::default());
        assert_eq!(mic_gain(65535.0, 0.25).scaler, 0.5);
        assert_eq!(mic_gain(65535.0, 2.0).scaler, 1.5);
        assert_eq!(mic_gain(65535.0, 1.2).scaler, 1.2);
        let g = mic_gain(65535.0, 1.5);
        assert_eq!(g.apply(1000), 1500);
        assert_eq!(g.apply(-1001), -1501);
        // 30000 * 1.5 = 45000 wraps as retail's word store does
        assert_eq!(g.apply(30000), (45000i32 - 65536) as i16);
        let half = mic_gain(32767.9, 1.0);
        assert_eq!(half.apply(10000), 4999);
        assert_eq!(mic_gain(0.0, 1.0).apply(12345), 0);
        let shell = crate::console::shell::Shell::new();
        assert_eq!(shell_mic_gain(&shell), MicGain::default());
    }

    #[test]
    fn talkers_are_the_last_300_ms_unmuted() {
        let mut l = VoiceLink::default();
        l.hear(
            vec![(5, vec![1]), (2, vec![1]), (7, vec![1])],
            1000.0,
            |c| c == 7,
        );
        assert_eq!(l.talkers(Some(2), 1299.0), vec![5]);
        // CoD2's list keeps our own number (heard under `voice_localEcho`).
        assert_eq!(l.talkers(None, 1299.0), vec![2, 5]);
        assert!(l.talkers(Some(2), 1300.0).is_empty());
        assert_eq!(l.take_heard().len(), 2);
        l.enabled = false;
        l.hear(vec![(5, vec![1])], 2000.0, |_| false);
        assert!(!l.talking(5, 2000.0));
    }

    #[test]
    fn cod2_own_talk_icon_needs_both_dvars() {
        let ready = VoiceState::Ready;
        assert!(cod2_own_talking(true, true, true, ready));
        assert!(!cod2_own_talking(true, false, true, ready));
        assert!(!cod2_own_talking(true, true, false, ready));
        assert!(!cod2_own_talking(false, true, true, ready));
        // CoD4's takes either.
        assert!(own_talking(true, false, true, ready));
    }

    /// The input records only while the talk key is down: one start on the
    /// press, one stop on the release, nothing while it stays up.
    #[test]
    fn the_input_records_only_while_talking() {
        use std::cell::RefCell;
        use std::rc::Rc;
        struct Rec(Rc<RefCell<Vec<bool>>>);
        impl VoiceInput for Rec {
            fn take(&mut self) -> Vec<i16> {
                Vec::new()
            }
            fn set_active(&mut self, on: bool) {
                self.0.borrow_mut().push(on);
            }
        }
        let Some(speex) = Speex::open(COD4_RATE) else {
            return;
        };
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut v = VoiceChat::with(COD4_RATE, Some(speex), Some(Box::new(Rec(log.clone()))));
        let mut link = VoiceLink::default();
        for sending in [false, true, true, false, false, true] {
            let f = VoiceFrame {
                sending,
                quality: 3,
                mic: MicGain::default(),
                save: None,
            };
            v.frame(&mut link, &f, None);
        }
        assert_eq!(*log.borrow(), [true, false, true]);
    }

    /// With the system's libspeex, a second of the tone at quality 3
    /// (1.7's `sv_voiceQuality`) is 50 frames of 20 bytes, 8000 bit/s, and
    /// decodes back to 160 samples a frame.
    #[test]
    fn cod4_voice_speex_frames_the_tone() {
        let Some(mut s) = Speex::open(COD4_RATE) else {
            return;
        };
        let mut t = Tone::new(COD4_RATE);
        let pcm = t.samples(COD4_RATE as usize);
        let frames: Vec<Vec<u8>> = pcm
            .chunks(FRAME_SAMPLES)
            .map(|c| s.encode(c.try_into().unwrap(), 3))
            .collect();
        assert_eq!(frames.len(), 50);
        assert!(
            frames.iter().all(|f| f.len() == 20),
            "{:?}",
            frames[0].len()
        );
        assert_eq!(s.bitrate(), 8000);
        assert_eq!(s.decode(&frames[10]).len(), FRAME_SAMPLES);
    }

    /// CoD2's codec: narrowband at 8192 Hz and quality 1 (1.3's
    /// `sv_voiceQuality`), 51.2 frames a second of 10 bytes (79 bits,
    /// Speex's 3950 bit/s mode reported at 8192 Hz), each decoding back to
    /// 160 samples that still carry the tone.
    #[test]
    fn cod2_voice_speex_frames_the_tone_at_8192_hz() {
        let Some(mut s) = Speex::open(COD2_RATE) else {
            return;
        };
        let q = vcod_cod2::net::voice::SV_VOICE_QUALITY;
        let mut t = Tone::new(COD2_RATE);
        let pcm = t.samples(COD2_RATE as usize);
        let frames: Vec<Vec<u8>> = pcm
            .as_chunks::<FRAME_SAMPLES>()
            .0
            .iter()
            .map(|c| s.encode(c, q))
            .collect();
        assert_eq!(frames.len(), 51);
        assert!(
            frames.iter().all(|f| f.len() == 10),
            "{:?}",
            frames.iter().map(Vec::len).collect::<Vec<_>>()
        );
        let out: Vec<i16> = frames.iter().flat_map(|f| s.decode(f)).collect();
        assert_eq!(out.len(), 51 * FRAME_SAMPLES);
        // The tone survives: the decoded half second past the codec's
        // start-up correlates with a 440 Hz sine at 8192 Hz.
        let tail = &out[out.len() / 2..];
        let (mut re, mut im, mut energy) = (0.0f64, 0.0f64, 0.0f64);
        for (i, &v) in tail.iter().enumerate() {
            let w = std::f64::consts::TAU * 440.0 * i as f64 / f64::from(COD2_RATE);
            re += f64::from(v) * w.cos();
            im += f64::from(v) * w.sin();
            energy += f64::from(v) * f64::from(v);
        }
        let n = tail.len() as f64;
        let tone = (re * re + im * im).sqrt() * 2.0 / n;
        let rms = (energy / n).sqrt();
        assert!(tone > 0.5 * rms * std::f64::consts::SQRT_2, "{tone} {rms}");
    }
}
