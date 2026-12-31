//! The client frame after a `fast_restart`. It draws, so the render gate
//! runs it.

use super::*;

/// A `fast_restart` ends the round's sounds on the client's next frame.
#[test]
fn a_fast_restart_stops_the_rounds_sounds() {
    use crate::audio::alias::{AliasRow, AliasTable, Channel, MasterSlave};
    let mut fs = Pk3Fs::empty();
    let samples = [0x80u8; 8000];
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + samples.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    // PCM, mono, 8 kHz, 8 bits
    for (v, wide) in [(1u32, false), (1, false), (8000, true), (8000, true)] {
        wav.extend(&v.to_le_bytes()[..if wide { 4 } else { 2 }]);
    }
    wav.extend([1, 0, 8, 0]);
    wav.extend(b"data");
    wav.extend((samples.len() as u32).to_le_bytes());
    wav.extend(samples);
    fs.overlay("sound/a.wav", wav);
    let row = AliasRow {
        name: "a".into(),
        file: "a.wav".into(),
        sequence: 0,
        vol: (1.0, 1.0),
        pitch: (1.0, 1.0),
        dist: (100.0, 1000.0),
        channel: Channel::Local,
        volume_row: Channel::Local as usize,
        streamed: false,
        looping: false,
        probability: 1,
        master_slave: MasterSlave::None,
        lod: (-1.0, -1.0),
        loadspec: String::new(),
        curve: None,
        secondary: None,
        start_delay_ms: 0,
        csv: String::new(),
        order: 0,
        subtitle: None,
    };
    let table = AliasTable {
        rows: HashMap::from([("a".into(), vec![row])]),
        ..Default::default()
    };
    let Some((mut r, _)) = crate::renderer::Renderer::headless_sized(&fs, false, 1, (64, 64))
    else {
        return;
    };
    let opts = crate::audio::AudioOpts {
        enabled: false,
        volume: 1.0,
        rate: 44100,
    };
    let mut audio = crate::audio::AudioSystem::with_aliases(opts, table);
    audio.on_gamestate("mp_x");
    let mut shell = crate::console::shell::Shell::new();
    shell.use_cod2_cvars();
    let localized = vcod_common::localize::Localized::load(&fs, "english");
    let ui = crate::frontend::Ui::without_menus(&fs);
    let mut fx = crate::fx::sim::FxSystem::new();
    let mut c = crate::cod2_client::Cod2Client::new(None);
    c.session = Some(Box::new(Cod2Session::new(None, Client::new(0, 0))));
    let mut cam = crate::camera::FlyCamera::new(Vec3::ZERO, 0.0);
    let voice = audio.play_local(&fs, "a").expect("the sound starts");
    for restart in [false, true] {
        if restart {
            c.session.as_mut().unwrap().server_command(b"n");
        }
        let mut cx = crate::session::ClientFrame {
            fs: &fs,
            home: &vcod_common::testing::home_of(&fs),
            shell: &shell,
            localized: &localized,
            audio: &mut audio,
            fx: &mut fx,
            ui: &ui,
            r: &mut r,
            console_open: false,
            time: 0.0,
            dt: 0.016,
        };
        c.pump(&mut cx, &mut cam);
        assert_eq!(audio.voice_source(voice).is_none(), restart);
    }
}
