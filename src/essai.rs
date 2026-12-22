// `clip_saver --essai <dossier> [h265,cpu,1080,fenetre]` : filme vraiment l'écran quelques
// secondes sans ouvrir de fenêtre, puis relit les fichiers produits et vérifie leur contenu.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::engine::{Cmd, Engine, Source, lock};
use crate::library::Library;
use crate::mp4;
use crate::packet::{Codec, SEC};
use crate::settings::Settings;
use crate::window::windows;

pub fn run(dir: &str, options: &str) {
    crate::encode::init_thread();
    if options == "micros" {
        // Une note de 1 s sur la sortie du PC ; quel micro la reçoit, et à quel volume ?
        let play = std::thread::spawn(|| {
            sleep(Duration::from_millis(1500));
            let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xBB\0\0\0\x77\x01\0\x02\0\x10\0data".to_vec();
            let n = 48_000u32;
            wav.extend((n * 2).to_le_bytes());
            wav.extend((0..n).flat_map(|i| (((i as f32 * 0.115_192).sin() * 1600.0) as i16).to_le_bytes()));
            let size = (wav.len() as u32 - 8).to_le_bytes();
            wav[4..8].copy_from_slice(&size);
            use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY};
            let _ = unsafe { PlaySoundW(windows::core::PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY) };
        });
        for (name, s) in crate::audio::listen_all(4.0).unwrap() {
            let rms = |s: &[[f32; 2]]| 20.0 * (s.iter().map(|v| v[0] * v[0]).sum::<f32>() / s.len() as f32).sqrt().max(1e-6).log10();
            let note = |s: &[[f32; 2]]| {
                let (mut re, mut im) = (0.0, 0.0);
                for (i, v) in s.iter().enumerate() {
                    let a = i as f32 * 0.115_192;
                    (re, im) = (re + v[0] * a.cos(), im + v[0] * a.sin());
                }
                20.0 * (2.0 * (re * re + im * im).sqrt() / s.len() as f32).max(1e-6).log10()
            };
            let (off, on) = (&s[9_600..57_600], &s[86_400..110_400]);
            println!("{name:45} avant {:6.1} dB, pendant {:6.1} dB, note {:6.1} dB", rms(off), rms(on), note(on));
        }
        return play.join().unwrap();
    }
    if options == "notif" {
        // Un exemple de chaque notif, avec les quatre styles de son.
        use crate::notif::{Kind, show};
        use crate::sound::{Cue, STYLES, play};
        for ((k, t, d), (style, name)) in [
            (Kind::Wait, "Sauvegarde du clip", "Rocket League"),
            (Kind::Saved, "Clip sauvé", "Rocket League, 1 minute"),
            (Kind::Record, "Enregistrement lancé", "Rocket League"),
            (Kind::Error, "La mémoire est coupée", "Réactive-la dans l'appli pour faire des clips"),
        ]
        .into_iter()
        .zip(STYLES)
        {
            println!("{name} : {t}");
            show(k, t, d);
            play(style, Cue::Clip);
            sleep(Duration::from_millis(1500));
        }
        return sleep(Duration::from_secs(5));
    }
    if options == "voix" {
        return voice(Path::new(dir));
    }
    if options == "decors" {
        return stills(Path::new(dir));
    }
    if options == "rendu" {
        return renders(Path::new(dir));
    }
    if options.contains("pistes") {
        return tracks(Path::new(dir));
    }
    let mut s = Settings { clip_secs: 5, beep: options.contains("bip"), limit_gb: 1000, notif: options.contains("notif"), ..Default::default() };
    if options.contains("h265") {
        s.codec = Codec::H265;
    }
    if options.contains("micro") {
        s.sound_pc = false;
    }
    if options.contains("cpu") {
        s.gpu_encoder = false;
    }
    if options.contains("1080") {
        (s.height, s.fps, s.mbps) = (1080, 60, 20);
    }
    let lib = Arc::new(Mutex::new(Library::open(Path::new(dir)).unwrap()));
    let mut e = Engine::start(s.clone(), lib.clone());
    let wait = |s: f32| sleep(Duration::from_secs_f32(s));
    if options.contains("stress") {
        // Change la qualité en boucle : chaque fois, tout l'encodage est démonté puis relancé.
        for i in 0..20 {
            e.send(Cmd::Apply(Settings { height: if i % 2 == 0 { 480 } else { 720 }, ..s.clone() }));
            let t = Instant::now();
            wait(0.3); // laisse partir l'ancienne mémoire
            while lock(&e.shared.status).buffered < SEC / 2 && t.elapsed() < Duration::from_secs(4) {
                wait(0.05);
            }
            let st = lock(&e.shared.status).clone();
            println!("tour {i} : mémoire {:.1} s en {:.1} s, erreur {:?}", st.buffered as f32 / 1e7, t.elapsed().as_secs_f32(), st.error);
            assert!(st.buffered > 0 && st.error.is_none());
        }
        return e.stop();
    }
    wait(4.0);
    e.send(Cmd::StartLong(Source::Screen));
    wait(5.0);
    e.send(Cmd::Clip);
    wait(1.5);
    e.send(Cmd::Clip); // rappuyer doit sauver encore toute la durée
    wait(3.0);
    e.send(Cmd::StopLong);
    wait(1.5);
    if options.contains("fenetre") {
        let w = windows().into_iter().find(|w| !w.small).expect("aucune fenêtre");
        println!("fenêtre : {} / {}, jeu {}", w.app, w.title, w.game);
        e.send(Cmd::StartLong(Source::Window(w.h, w.app)));
        wait(4.0);
        e.send(Cmd::StopLong);
        wait(1.5);
        let m = crate::screen::monitors().remove(0);
        println!("écran à part : {} {}", m.name, m.size);
        e.send(Cmd::StartLong(Source::Monitor(m.h, m.name)));
        wait(4.0);
        e.send(Cmd::StopLong);
        wait(1.5);
    }
    let st = lock(&e.shared.status).clone();
    println!("mémoire {:.1} s, {} Ko, {:?}, erreur {:?}", st.buffered as f32 / 1e7, st.bytes / 1024, st.message, st.error);
    e.stop();

    let lib = lock(&lib);
    assert_eq!(lib.clips().filter(|(id, c)| !id.starts_with("Long") && c.secs > 4.8).count(), 2, "deux appuis, deux clips entiers");
    for (id, c) in lib.clips() {
        let p = lib.path(id);
        let real = mp4::duration(&p).unwrap() as f32 / SEC as f32;
        println!("{id} : {:.2} s annoncées, {real:.2} s lues, {} pistes son, {} Ko", c.secs, mp4::audio_tracks(&p), c.size / 1024);
        println!("  volume maximal : {:?}", peaks(&p));
        assert_eq!(mp4::audio_tracks(&p), 4);
        assert!((real - c.secs).abs() < 0.3);
        match mp4::frame_at(&p, 2 * SEC) {
            Ok(img) => img.save(lib.thumb(id)).unwrap(),
            Err(e) => println!("  image illisible ici : {e}"),
        }
    }

    // Découpe de 2 à 5 s sans la voix, sur l'enregistrement long.
    let long = lib.clips().find(|(id, _)| id.starts_with("Long")).map(|(id, _)| lib.path(id)).unwrap();
    let cut = lib.work_dir().join("decoupe.mp4");
    let _ = std::fs::remove_file(&cut);
    let d = mp4::trim(&long, &cut, 2 * SEC, 5 * SEC, false).unwrap();
    let real = mp4::duration(&cut).unwrap();
    println!("découpe : {:.2} s, {:.2} s lues, {} piste son", d as f32 / 1e7, real as f32 / 1e7, mp4::audio_tracks(&cut));
    println!("  volume maximal : {:?}", peaks(&cut));
    assert_eq!(mp4::audio_tracks(&cut), 1);
    // Avec la voix, les pistes doivent rester dans le même ordre.
    let whole = lib.work_dir().join("decoupe avec voix.mp4");
    mp4::trim(&long, &whole, 2 * SEC, 5 * SEC, true).unwrap();
    println!("découpe avec voix, volume maximal : {:?}", peaks(&whole));
    // Le début recule jusqu'à l'image complète d'avant : une demi-seconde au plus.
    assert!(d > 3 * SEC - SEC / 5 && d < 3 * SEC + SEC * 7 / 10 && (real - d).abs() < SEC / 5);

    // Lecture muette pendant deux secondes.
    let mut p = crate::player::Player::open(&long).unwrap();
    p.set_volume(0.0);
    p.play();
    let mut images = 0;
    for _ in 0..200 {
        images += p.frame().unwrap().is_some() as u32;
        sleep(Duration::from_millis(10));
    }
    assert_eq!(p.active(), [true, true, false, false, false], "le lecteur doit jouer le mélange");
    println!("lecture : {images} images, position {:.2} s sur {:.2} s, échec {}", p.time(), p.duration(), p.failed());
}

// Chaque image PNG du dossier devient un clip fixe de 12 s, pour les captures de démonstration.
fn stills(dir: &Path) {
    use crate::encode::{AAC_FRAME, AacEncoder, RATE, VideoEncoder};
    use crate::packet::{CHAT, MIC, MIX, PC, VideoFormat};
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM};
    let gpu = crate::screen::Gpu::open("", "").unwrap();
    for f in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "png")) {
        let img = image::open(&f).unwrap().to_rgba8();
        let (w, h) = img.dimensions();
        let raw: Vec<u8> = img.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        let bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        let tex = crate::screen::texture(&gpu.device, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, bind, 0, false).unwrap();
        unsafe { gpu.context.UpdateSubresource(&tex, 0, None, raw.as_ptr().cast(), w * 4, 0) };
        let format = VideoFormat { codec: Codec::H264, w, h, fps: 30, bitrate: 12_000_000, header: vec![] };
        let mut enc = VideoEncoder::new(&gpu, format, true).unwrap();
        let mut scaler = crate::screen::Scaler::new(&gpu, (w, h), (w, h), 30).unwrap();
        let mut out = Vec::new();
        for n in 0..360 {
            let t = scaler.scale(&tex, RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 }).unwrap();
            enc.encode(&gpu, t, n * SEC / 30, &mut out).unwrap();
        }
        for track in [MIX, PC, MIC, CHAT] {
            let mut aac = AacEncoder::new(track).unwrap();
            for k in 0..12 * RATE as usize / AAC_FRAME {
                aac.encode(&[[0.0; 2]; AAC_FRAME], (k * AAC_FRAME) as i64 * SEC / RATE as i64, &mut out).unwrap();
            }
        }
        out.sort_by_key(|p| p.pts);
        mp4::write(&f.with_extension("mp4"), &enc.format, out.into_iter()).unwrap();
    }
}

// Un montage de deux morceaux (texte, zoom, ralenti) dans chaque format, puis relecture.
fn renders(dir: &Path) {
    use crate::render::{Job, Kind, Options, Piece, Place, Setup, Shape, render};
    let src = dir.join("source.mp4");
    let len = mp4::duration(&src).unwrap() as f64 / SEC as f64;
    let a = Piece { text: "Énorme but à la dernière seconde !".into(), ..Piece::new("", 0.5, 2.5) };
    let b = Piece { speed: 0.5, zoom: 2.0, x: 0.2, y: 0.2, text: "Ralenti".into(), place: Place::Top, ..Piece::new("", 1.0, 2.0) };
    let two: Vec<_> = [a, b].map(|p| (src.clone(), p)).into();
    let whole = vec![(src.clone(), Piece::new("", 0.0, len))];
    let base = Options { limit_mb: 0, ..Default::default() };
    for (name, pieces, o, hardware) in [
        ("entier", &whole, base.clone(), true),
        ("discord", &two, Options { limit_mb: 20, ..base.clone() }, true),
        ("serre", &whole, Options { limit_mb: 1, ..base.clone() }, true),
        ("vertical", &two, Options { shape: Shape::Vertical, ..base.clone() }, true),
        ("bandes", &two, Options { shape: Shape::Vertical, fill: false, ..base.clone() }, true),
        ("h265", &two, Options { kind: Kind::H265, ..base.clone() }, true),
        ("processeur", &two, base.clone(), false),
        ("anime", &two, Options { kind: Kind::Gif, limit_mb: 20, ..base.clone() }, true),
    ] {
        let volumes = if name == "discord" { [1.0, 0.5, 1.0] } else { [1.0; 3] };
        let set = Setup { gpu: String::new(), screen: String::new(), hardware, volumes };
        let gif = o.kind == Kind::Gif;
        let dst = dir.join(format!("{name}.{}", if gif { "gif" } else { "mp4" }));
        let t = Instant::now();
        render(pieces, &o, &set, &dst, &Job::default()).unwrap_or_else(|e| panic!("{name} : {}", e.message()));
        let size = std::fs::metadata(&dst).unwrap().len();
        let want: f64 = pieces.iter().map(|p| p.1.secs()).sum();
        println!("{name:11} {:5} Ko en {:.1} s", size / 1024, t.elapsed().as_secs_f32());
        assert!(o.limit_mb == 0 || size <= o.limit_mb as u64 * 1_000_000);
        if gif {
            continue;
        }
        let real = mp4::duration(&dst).unwrap() as f64 / SEC as f64;
        let peak = peaks(&dst);
        println!("            {real:.2} s pour {want:.2} s, volume {peak:?}");
        assert!((real - want).abs() < 0.12 && peak.len() == 1);
        for (k, t) in [(1, 1.0), (2, want - 0.6)] {
            if let Ok(img) = mp4::frame_at(&dst, (t * SEC as f64) as i64) {
                img.save(dir.join(format!("{name} {k}.png"))).unwrap();
            }
        }
    }
    println!("source : volume {:?}", peaks(&src));
}

// Son le plus fort de chaque piste, entre 0 et 1, dans l'ordre du fichier.
fn peaks(path: &Path) -> Vec<(u32, f32)> {
    use windows::Win32::Media::MediaFoundation::MFCreateSourceReaderFromURL;
    let r = unsafe { MFCreateSourceReaderFromURL(&windows::core::HSTRING::from(path), None).unwrap() };
    let audio = mp4::streams(&r).unwrap().into_iter().filter(|s| !s.1);
    audio.map(|(i, _)| (i, peak(path, i))).collect()
}

fn peak(path: &Path, track: u32) -> f32 {
    pcm(path, track).map_or(-1.0, |v| v.iter().fold(0.0, |m, s| s.abs().max(m)))
}

// Tous les échantillons d'une piste, voies alternées.
fn pcm(path: &Path, track: u32) -> windows::core::Result<Vec<f32>> {
    use windows::Win32::Media::MediaFoundation::*;
    {
        unsafe {
            let r = MFCreateSourceReaderFromURL(&windows::core::HSTRING::from(path), None)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            r.SetStreamSelection(track, true)?;
            r.SetCurrentMediaType(track, None, &t)?;
            let mut all = Vec::new();
            loop {
                let (mut flags, mut s) = (0, None);
                r.ReadSample(track, 0, None, Some(&mut flags), None, Some(&mut s))?;
                if let Some(s) = s {
                    let b = crate::encode::sample_bytes(&s)?;
                    all.extend(b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(all);
                }
            }
        }
    }
}

// Passe la piste micro d'un vrai clip dans le nettoyage et compare avant et après.
fn voice(clip: &Path) {
    use crate::voice::{LEAD, Voice, VoiceConfig};
    use windows::Win32::Media::MediaFoundation::MFCreateSourceReaderFromURL;
    let list = unsafe { mp4::streams(&MFCreateSourceReaderFromURL(&windows::core::HSTRING::from(clip), None).unwrap()).unwrap() };
    let tracks: Vec<_> = list.iter().filter(|s| !s.1).map(|s| pcm(clip, s.0).unwrap()).collect();
    let pairs = |v: &[f32]| v.chunks_exact(2).map(|c| [c[0], c[1]]).collect::<Vec<_>>();
    let raw = pairs(&tracks[2]);
    let cfg = VoiceConfig { denoise: true, level: true, duck: true, volume: 1.0 };
    let (mut v, t) = (Voice::new(), Instant::now());
    let pc = pairs(&tracks[1]);
    let out: Vec<_> = raw.chunks(1024).zip(pc.chunks(1024)).flat_map(|(c, p)| v.process(c, p, cfg)).collect();
    let ms = t.elapsed().as_secs_f32() * 1000.0 / (raw.len() as f32 / 48_000.0);
    // Volume par tranche de 10 ms, en dB : le fond (10 % les plus faibles) et la voix.
    let stats = |name: &str, s: &[[f32; 2]], talk: &dyn Fn(usize) -> bool| {
        let db = |v: f32| 20.0 * v.max(1e-6).log10();
        let list: Vec<(bool, f32)> = s.chunks(480).enumerate().map(|(i, c)| (talk(i), (c.iter().map(|v| v[0] * v[0]).sum::<f32>() / c.len() as f32).sqrt())).collect();
        let mean = |on: bool| {
            let v: Vec<f32> = list.iter().filter(|x| x.0 == on).map(|x| x.1 * x.1).collect();
            db((v.iter().sum::<f32>() / v.len().max(1) as f32).sqrt())
        };
        println!("{name:14} voix {:6.1} dB, reste {:6.1} dB", mean(true), mean(false));
    };
    let talk = |i: usize| out.get(i * 480 + LEAD).is_some_and(|o| o[1] > 0.5);
    let n = (0..raw.len() / 480).filter(|i| talk(*i)).count();
    println!("{} s, dont {:.1} s de voix, calcul {ms:.1} ms par seconde", raw.len() / 48_000, n as f32 / 100.0);
    stats("PC", &pc, &talk);
    stats("micro brut", &raw, &talk);
    stats("micro nettoyé", &out[LEAD..], &talk);
    let pc = pairs(&tracks[1]);
    // Tranche par tranche de 5 s : volume du mélange, du PC et du micro, ressemblance et décalage.
    let mix = pairs(&tracks[0]);
    let db = |s: &[[f32; 2]]| 20.0 * (s.iter().map(|v| v[0] * v[0]).sum::<f32>() / s.len().max(1) as f32).sqrt().max(1e-6).log10();
    for k in 0..pc.len().min(raw.len()) / 240_000 {
        let r = k * 240_000..(k + 1) * 240_000;
        let (a, b) = (&pc[r.clone()], &raw[r.clone()]);
        let mut best = (0f64, 0i64);
        for lag in (-4800..4800i64).step_by(2) {
            let (mut ab, mut aa, mut bb) = (0f64, 0f64, 0f64);
            for i in (4800..230_000usize).step_by(5) {
                let (x, y) = (a[i][0] as f64, b[(i as i64 + lag) as usize][0] as f64);
                (ab, aa, bb) = (ab + x * y, aa + x * x, bb + y * y);
            }
            let c = ab / (aa * bb).sqrt().max(1e-9);
            if c.abs() > best.0.abs() { best = (c, lag) }
        }
        println!("  {:2} s : mélange {:6.1}, PC {:6.1}, micro {:6.1}, nettoyé {:6.1}, ressemblance {:.2} à {:.1} ms", k * 5, db(&mix[r.clone()]), db(a), db(b), db(&out[r]), best.0, best.1 as f32 / 48.0);
    }
    // Décalage réel entre l'entrée et la sortie.
    let best = (LEAD - 300..LEAD + 300).max_by_key(|d| {
        ((0..raw.len() - LEAD - 300).step_by(3).map(|i| raw[i][0] as f64 * out[i + d][0] as f64).sum::<f64>() * 1e6) as i64
    });
    println!("retard mesuré {best:?}, prévu {LEAD}");
}

// Quelle piste entend-on vraiment ? Clip noir avec une note différente par piste,
// joué par le lecteur puis écouté à la sortie du PC.
fn tracks(dir: &Path) {
    use crate::encode::{AAC_FRAME, AacEncoder, RATE, VideoEncoder};
    use crate::packet::{MIC, MIX, PC, VideoFormat};
    const NOTES: [f32; 3] = [523.0, 1319.0, 2637.0]; // mélange, PC, micro
    let gpu = crate::screen::Gpu::open("", "").unwrap();
    let format = VideoFormat { codec: Codec::H264, w: 320, h: 180, fps: 30, bitrate: 500_000, header: vec![] };
    let mut enc = VideoEncoder::new(&gpu, format, true).unwrap();
    let mut packets = Vec::new();
    let black = gpu.nv12(320, 180, false).unwrap();
    for n in 0..120 {
        enc.encode(&gpu, &black, n * SEC / 30, &mut packets).unwrap();
    }
    for (track, note) in [MIX, PC, MIC].into_iter().zip(NOTES) {
        let mut aac = AacEncoder::new(track).unwrap();
        for k in 0..4 * RATE as usize / AAC_FRAME {
            let wave = |i: usize| (std::f32::consts::TAU * note * (k * AAC_FRAME + i) as f32 / RATE as f32).sin() * 0.3;
            let frames: Vec<_> = (0..AAC_FRAME).map(|i| [wave(i); 2]).collect();
            aac.encode(&frames, (k * AAC_FRAME) as i64 * SEC / RATE as i64, &mut packets).unwrap();
        }
    }
    packets.sort_by_key(|p| p.pts);
    let file = dir.join("notes.mp4");
    mp4::write(&file, &enc.format, packets.into_iter()).unwrap();
    // Note dominante de chaque piste, dans l'ordre rendu par `streams`, avant et après découpe.
    let whole = dir.join("notes coupées.mp4");
    let _ = std::fs::remove_file(&whole);
    mp4::trim(&file, &whole, 0, 3 * SEC, true).unwrap();
    for f in [&file, &whole] {
        let list = unsafe {
            mp4::streams(&windows::Win32::Media::MediaFoundation::MFCreateSourceReaderFromURL(&windows::core::HSTRING::from(f.as_path()), None).unwrap()).unwrap()
        };
        let heard: Vec<f32> = list
            .iter()
            .filter(|s| !s.1)
            .map(|s| {
                let v = pcm(f, s.0).unwrap();
                let mono: Vec<f32> = v.iter().step_by(2).skip(9_600).take(48_000).copied().collect();
                mono.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32
            })
            .collect();
        println!("notes lues dans {:?} : {heard:?}, attendu {NOTES:?}, ordre {list:?}", f.file_name().unwrap());
        assert!(heard.iter().zip(NOTES).all(|(a, b)| (a - b).abs() < 5.0), "pistes dans le mauvais ordre");
    }
    for choice in [None, Some(1), Some(2), Some(3)] {
        let mut p = crate::player::Player::open(&file).unwrap();
        p.set_volume(0.3);
        while !p.ready() {
            sleep(Duration::from_millis(10));
        }
        let _ = p.frame();
        if let Some(c) = choice {
            p.choose_audio(c).unwrap();
        }
        p.play();
        let ear = std::thread::spawn(|| {
            crate::encode::init_thread();
            sleep(Duration::from_millis(800));
            crate::audio::listen(1.5).unwrap()
        });
        while !ear.is_finished() {
            let _ = p.frame(); // sans demande d'image, le lecteur n'avance pas
            sleep(Duration::from_millis(10));
        }
        let heard = ear.join().unwrap();
        let power = NOTES.map(|f| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, s) in heard.iter().enumerate() {
                let a = std::f32::consts::TAU * f * i as f32 / RATE as f32;
                (re, im) = (re + s[0] * a.cos(), im + s[0] * a.sin());
            }
            (re * re + im * im).sqrt() / heard.len().max(1) as f32
        });
        let loud = heard.iter().map(|s| s[0].abs()).fold(0.0, f32::max);
        println!("  position {:.2}, pause {}, écouté {} échantillons, max {loud:.3}", p.time(), p.paused(), heard.len());
        println!("choix {choice:?}, actives {:?} : mélange {:.4}, PC {:.4}, micro {:.4}", p.active(), power[0], power[1], power[2]);
    }
}
