// Son du PC et du micro (WASAPI), calés sur la même horloge que l'image.

use std::collections::VecDeque;
use std::sync::Arc;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::core::{HSTRING, IUnknown, Interface, Result, implement, w};

use crate::encode::{AAC_FRAME, AacEncoder, RATE, init_thread};
use crate::packet::{CHAT, MIC, MIX, PC, Packet, SEC};
use crate::voice::{self, LEAD, Voice};

/// Horloge commune à l'image et au son, en unités de 100 ns.
pub fn now() -> i64 {
    let (mut c, mut f) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (c as i128 * SEC as i128 / f as i128) as i64
}

fn to_samples(t: i64) -> i64 {
    (t as i128 * RATE as i128 / SEC as i128) as i64
}

fn to_time(s: i64) -> i64 {
    (s as i128 * SEC as i128 / RATE as i128) as i64
}

const LATE: i64 = RATE as i64 / 20; // 50 ms

/// Range le son à sa vraie place dans le temps et comble les trous par du silence.
/// (Windows n'envoie rien du tout quand le PC est silencieux.)
#[derive(Default)]
struct Timeline {
    start: i64,
    buf: VecDeque<[f32; 2]>,
}

impl Timeline {
    fn push(&mut self, at: i64, mut frames: &[[f32; 2]]) {
        let end = self.start + self.buf.len() as i64;
        // Petit écart : on colle au précédent pour éviter les craquements.
        // ponytail: une carte son qui dérive se recale d'un coup tous les 50 ms d'écart.
        if at > end + LATE {
            self.buf.extend(std::iter::repeat_n([0.0; 2], (at - end).min(RATE as i64 * 5) as usize));
        } else if at < end - LATE {
            frames = &frames[((end - at) as usize).min(frames.len())..];
        }
        self.buf.extend(frames);
    }

    /// Rend exactement `n` échantillons à partir de `start`.
    fn pop(&mut self, n: usize) -> Vec<[f32; 2]> {
        let mut v: Vec<_> = self.buf.drain(..n.min(self.buf.len())).collect();
        v.resize(n, [0.0; 2]);
        self.start += n as i64;
        v
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Pc,
    Mic,
    Chat,
}

enum Target {
    Device(IMMDevice),
    /// Le son d'un programme et de ses enfants (vrai), ou tout sauf lui (faux).
    Process(u32, bool),
}

// Vrai si ce Windows sait séparer le son par programme (Windows 10 2004 et plus).
static SPLIT: AtomicBool = AtomicBool::new(true);

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Ready(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Ready_Impl {
    fn ActivateCompleted(&self, _: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

fn process_client(pid: u32, only: bool) -> Result<IAudioClient> {
    use windows::Win32::System::Com::BLOB;
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
    use windows::Win32::System::Variant::VT_BLOB;
    unsafe {
        let mut p = AUDIOCLIENT_ACTIVATION_PARAMS { ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, ..Default::default() };
        p.Anonymous.ProcessLoopbackParams = AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
            TargetProcessId: pid,
            ProcessLoopbackMode: if only { PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE } else { PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE },
        };
        let blob = BLOB { cbSize: size_of_val(&p) as u32, pBlobData: (&mut p as *mut AUDIOCLIENT_ACTIVATION_PARAMS).cast() };
        // Jamais libéré par Windows : la mémoire pointée est à nous.
        let v = ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 { vt: VT_BLOB, Anonymous: PROPVARIANT_0_0_0 { blob }, ..Default::default() }),
            },
        });
        let (tx, rx) = channel();
        let done: IActivateAudioInterfaceCompletionHandler = Ready(tx).into();
        let op = ActivateAudioInterfaceAsync(w!("VAD\\Process_Loopback"), &IAudioClient::IID, Some(&*v), &done)?;
        rx.recv_timeout(Duration::from_secs(2)).map_err(|_| crate::encode::fail("Windows ne répond pas"))?;
        let (mut hr, mut got) = (Default::default(), None::<IUnknown>);
        op.GetActivateResult(&mut hr, &mut got)?;
        hr.ok()?;
        got.ok_or_else(|| crate::encode::fail("Son du programme indisponible"))?.cast()
    }
}

/// Le premier processus de Discord, parent de tous les autres.
fn discord() -> Option<u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut all = Vec::new();
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let name = String::from_utf16_lossy(&e.szExeFile).trim_end_matches('\0').to_lowercase();
            if ["discord.exe", "discordptb.exe", "discordcanary.exe"].contains(&name.as_str()) {
                all.push((e.th32ProcessID, e.th32ParentProcessID));
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = windows::Win32::Foundation::CloseHandle(snap);
        all.iter().find(|p| !all.iter().any(|q| q.0 == p.1)).map(|p| p.0)
    }
}

struct Source {
    id: String,
    role: Role,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    line: Timeline,
}

impl Source {
    fn open(target: &Target, id: String, role: Role, start: i64) -> Result<Self> {
        unsafe {
            let client: IAudioClient = match target {
                Target::Device(d) => d.Activate(CLSCTX_ALL, None)?,
                Target::Process(pid, only) => process_client(*pid, *only)?,
            };
            let loopback = role != Role::Mic;
            let format = WAVEFORMATEX {
                wFormatTag: 3, // nombres à virgule 32 bits
                nChannels: 2,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                | if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SEC / 2, 0, &format, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self { id, role, client, capture, line: Timeline { start, buf: VecDeque::new() } })
        }
    }

    fn read(&mut self) -> Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut n, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
                self.capture.GetBuffer(&mut data, &mut n, &mut flags, None, Some(&mut at))?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let bad_time = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                let at = to_samples(if bad_time || at == 0 { now() } else { at as i64 });
                if silent || data.is_null() {
                    self.line.push(at, &vec![[0.0; 2]; n as usize]);
                } else {
                    self.line.push(at, std::slice::from_raw_parts(data.cast(), n as usize));
                }
                self.capture.ReleaseBuffer(n)?;
            }
            Ok(())
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn device_id(d: &IMMDevice) -> Result<String> {
    unsafe {
        let p = d.GetId()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0.cast()));
        Ok(s)
    }
}

/// (identifiant, nom) des micros branchés.
pub fn mics() -> Vec<(String, String)> {
    let list = || -> Result<Vec<_>> {
        unsafe {
            let c = enumerator()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            (0..c.GetCount()?)
                .map(|i| {
                    let d = c.Item(i)?;
                    let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                    Ok((device_id(&d)?, name))
                })
                .collect()
        }
    };
    list().unwrap_or_default()
}

#[derive(Clone, PartialEq)]
pub struct AudioConfig {
    pub pc: bool,
    pub mic: bool,
    pub mic_id: String,
    pub split: bool, // Discord à part
}

// Les casques comme l'Arctis 7 ont deux sorties (jeu et discussion) : on écoute les deux.
fn wanted(cfg: &AudioConfig) -> Result<Vec<(Target, String, Role)>> {
    unsafe {
        let e = enumerator()?;
        let mut v: Vec<(Target, String, Role)> = Vec::new();
        let chat = if cfg.pc && cfg.split && SPLIT.load(Ordering::Relaxed) { discord() } else { None };
        if let Some(pid) = chat {
            v.push((Target::Process(pid, true), format!("discord {pid}"), Role::Chat));
            v.push((Target::Process(pid, false), format!("reste {pid}"), Role::Pc));
        } else if cfg.pc {
            for role in [eConsole, eCommunications] {
                if let Ok(d) = e.GetDefaultAudioEndpoint(eRender, role) {
                    let id = device_id(&d)?;
                    if !v.iter().any(|x| x.1 == id) {
                        v.push((Target::Device(d), id, Role::Pc));
                    }
                }
            }
        }
        if cfg.mic {
            let chosen = if cfg.mic_id.is_empty() { None } else { e.GetDevice(&HSTRING::from(&cfg.mic_id)).ok() };
            let chosen = chosen.filter(|d| d.GetState().is_ok_and(|s| s == DEVICE_STATE_ACTIVE));
            if let Some(d) = chosen.or_else(|| e.GetDefaultAudioEndpoint(eCapture, eCommunications).ok()) {
                let id = device_id(&d)?;
                v.push((Target::Device(d), id, Role::Mic));
            }
        }
        Ok(v)
    }
}

/// Capture le son dans un thread jusqu'à ce qu'on le lâche.
pub struct AudioThread {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl AudioThread {
    pub fn start(cfg: AudioConfig, tx: Sender<Packet>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let join = thread::spawn(move || {
            init_thread();
            if let Err(e) = run(&cfg, &tx, &s) {
                eprintln!("Son arrêté : {e}");
            }
        });
        Self { stop, join: Some(join) }
    }
}

impl AudioThread {
    /// Le fil s'est arrêté tout seul : plus aucun son n'arrive.
    pub fn dead(&self) -> bool {
        self.join.as_ref().is_some_and(|j| j.is_finished())
    }
}

impl Drop for AudioThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn run(cfg: &AudioConfig, tx: &Sender<Packet>, stop: &AtomicBool) -> Result<()> {
    let mut enc = [AacEncoder::new(MIX)?, AacEncoder::new(PC)?, AacEncoder::new(MIC)?, AacEncoder::new(CHAT)?];
    let mut pos = to_samples(now());
    let mut sources: Vec<Source> = Vec::new();
    let mut check = Instant::now();
    let mut packets = Vec::new();
    let mut voice = Voice::new();
    while !stop.load(Ordering::Relaxed) {
        // Casque branché ou débranché : on suit la sortie par défaut de Windows.
        if Instant::now() >= check {
            check = Instant::now() + Duration::from_secs(2);
            let list = wanted(cfg).unwrap_or_default();
            sources.retain(|s| list.iter().any(|(_, id, l)| (id, *l) == (&s.id, s.role)));
            for (dev, id, role) in list {
                if !sources.iter().any(|s| (&s.id, s.role) == (&id, role)) {
                    // Le nettoyage de la voix prend 21 ms : le micro est lu avec 21 ms d'avance.
                    let start = pos + if role != Role::Mic { 0 } else { LEAD as i64 };
                    match Source::open(&dev, id, role, start) {
                        Ok(s) => sources.push(s),
                        Err(e) => {
                            eprintln!("Source audio ignorée : {e}");
                            if matches!(dev, Target::Process(..)) {
                                SPLIT.store(false, Ordering::Relaxed); // retour au son du PC entier
                                check = Instant::now();
                            }
                        }
                    }
                }
            }
        }
        sources.retain_mut(|s| s.read().is_ok());

        // 200 ms de marge pour laisser arriver tout le son avant de mélanger.
        while to_samples(now()) - pos >= AAC_FRAME as i64 + RATE as i64 / 5 {
            let mut pc = vec![[0.0f32; 2]; AAC_FRAME];
            let mut mic = pc.clone();
            let mut chat = pc.clone();
            let mut far = pc.clone(); // son du PC, avec la même avance que le micro
            for s in &mut sources {
                if s.role != Role::Mic {
                    for (d, v) in far.iter_mut().zip(s.line.buf.iter().skip(LEAD)) {
                        d[0] += v[0];
                        d[1] += v[1];
                    }
                }
                let dst = match s.role {
                    Role::Pc => &mut pc,
                    Role::Mic => &mut mic,
                    Role::Chat => &mut chat,
                };
                for (d, v) in dst.iter_mut().zip(s.line.pop(AAC_FRAME)) {
                    d[0] += v[0];
                    d[1] += v[1];
                }
            }
            let cfg_voice = *voice::CONFIG.lock().unwrap_or_else(|e| e.into_inner());
            let clean = if cfg.mic { voice.process(&mic, &far, cfg_voice) } else { vec![[0.0; 2]; AAC_FRAME] };
            let mic: Vec<_> = clean.iter().map(|v| [v[0]; 2]).collect();
            let mix: Vec<_> = pc
                .iter()
                .zip(&clean)
                .zip(&chat)
                .map(|((p, [v, speech]), c)| {
                    // Le jeu baisse pendant que tu parles, dans le mélange seulement.
                    let k = if cfg_voice.duck { 1.0 - 0.55 * speech } else { 1.0 };
                    [voice::soft(p[0] * k + c[0] + v), voice::soft(p[1] * k + c[1] + v)]
                })
                .collect();
            for (e, frames) in enc.iter_mut().zip([&mix, &pc, &mic, &chat]) {
                e.encode(frames, to_time(pos), &mut packets)?;
            }
            pos += AAC_FRAME as i64;
        }
        for p in packets.drain(..) {
            if tx.send(p).is_err() {
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Écoute en même temps toutes les sorties et tous les micros branchés (pour l'essai).
pub fn listen_all(secs: f32) -> Result<Vec<(String, Vec<[f32; 2]>)>> {
    let start = to_samples(now());
    let mut list = Vec::new();
    for (flow, loopback) in [(eRender, true), (eCapture, false)] {
        unsafe {
            let c = enumerator()?.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            for i in 0..c.GetCount()? {
                let d = c.Item(i)?;
                let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                match Source::open(&Target::Device(d.clone()), name.clone(), if loopback { Role::Pc } else { Role::Mic }, start) {
                    Ok(s) => list.push(s),
                    Err(e) => println!("{name} : {e}"),
                }
            }
        }
    }
    let end = Instant::now() + Duration::from_secs_f32(secs);
    while Instant::now() < end {
        for s in &mut list {
            s.read()?;
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(list.iter_mut().map(|s| (s.id.clone(), s.line.pop((secs * RATE as f32) as usize))).collect())
}

/// Écoute la sortie principale du PC (pour l'essai).
pub fn listen(secs: f32) -> Result<Vec<[f32; 2]>> {
    let start = to_samples(now());
    let dev = unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole)? };
    let mut s = Source::open(&Target::Device(dev.clone()), String::new(), Role::Pc, start)?;
    let end = Instant::now() + Duration::from_secs_f32(secs);
    while Instant::now() < end {
        s.read()?;
        thread::sleep(Duration::from_millis(10));
    }
    Ok(std::mem::take(&mut s.line.buf).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_keeps_sound_in_place() {
        let mut t = Timeline { start: 0, buf: VecDeque::new() };
        t.push(0, &[[1.0; 2]; 480]);
        t.push(48_000, &[[0.5; 2]; 480]); // rien pendant une seconde
        let v = t.pop(48_480);
        assert_eq!((v[479][0], v[480][0], v[47_999][0], v[48_000][0]), (1.0, 0.0, 0.0, 0.5));
    }

    #[test]
    fn small_jitter_is_glued_and_missing_sound_is_silence() {
        let mut t = Timeline { start: 0, buf: VecDeque::new() };
        t.push(0, &[[1.0; 2]; 480]);
        t.push(490, &[[1.0; 2]; 480]);
        assert_eq!(t.buf.len(), 960);
        assert_eq!(t.pop(1024).len(), 1024);
        assert_eq!(t.start, 1024);
    }

    #[test]
    fn overlap_is_dropped() {
        let mut t = Timeline { start: 0, buf: VecDeque::new() };
        t.push(0, &[[1.0; 2]; 9600]);
        t.push(0, &[[0.5; 2]; 9600]);
        assert_eq!(t.buf.len(), 9600);
    }
}
