//! The spectrum with Data2G, VARA HF and XARA: from a sound input of this
//! computer with any of them, and from XARA's own web page.
use super::everyone::modem_showing;
use super::vara_hf::snapshot;
use super::*;
use mc_core::app::{TelemetryLinkView, TelemetryView};
use mc_core::profile::SpectrumSource;
use mercury_adapter::fake_ws::FakeWs;
use mercury_adapter::sound::{tone, SoundInputs, SoundStream};
use mercury_adapter::telemetry::Spectrum;
use mercury_adapter::ModemDriver;
use std::sync::{Arc, Mutex};

const RATE: u32 = 48_000;
const OPENED: &str = "BCAST PORT 3\r";

type Blocks = mpsc::Sender<Result<Vec<f32>, String>>;

/// Sound inputs of which only `Line 1` exists, which every modem on this
/// computer uses; the newest one's sound end is
/// left in the slot.
fn inputs() -> (SoundInputs, Arc<Mutex<Option<Blocks>>>) {
    let slot = Arc::new(Mutex::new(None));
    let kept = slot.clone();
    let open = move |name: &str| {
        if name != "Line 1" {
            return Err(format!("{name} was not found"));
        }
        let (tx, blocks) = mpsc::channel(64);
        *kept.lock().unwrap() = Some(tx);
        Ok(SoundStream { rate: RATE, blocks, keep: Box::new(()) })
    };
    let used_by = |port| if port > 0 { Ok("Line 1".into()) } else { Err("no modem".into()) };
    (SoundInputs { open: Arc::new(open), used_by: Arc::new(used_by) }, slot)
}

async fn link(app: &App, what: &str, want: impl Fn(&TelemetryLinkView) -> bool) -> TelemetryView {
    view(app, what, |t| want(&t.link)).await
}

async fn view(app: &App, what: &str, want: impl Fn(&TelemetryView) -> bool) -> TelemetryView {
    let end = tokio::time::Instant::now() + common::secs(15);
    loop {
        let t = *snapshot(&app.h).await.telemetry;
        if want(&t) {
            return t;
        }
        assert!(tokio::time::Instant::now() < end, "not {what}: {:?}", t.link);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn up(l: &TelemetryLinkView) -> bool {
    *l == TelemetryLinkView::Up
}

/// The loudest pitch of the next spectrum, while `feed` keeps the sound coming.
async fn loudest(app: &App, feed: impl Fn()) -> f64 {
    let mut spectra = app.h.spectrum();
    let end = tokio::time::Instant::now() + common::secs(15);
    loop {
        feed();
        if let Ok(Ok(())) = tokio::time::timeout(Duration::from_millis(100), spectra.changed()).await {
            if let Some(s) = spectra.borrow_and_update().clone() {
                return pitch(&s);
            }
        }
        assert!(tokio::time::Instant::now() < end, "no spectrum");
    }
}

fn pitch(s: &Spectrum) -> f64 {
    let (i, _) = s.bins.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
    i as f64 * f64::from(s.sample_rate) / 2.0 / s.bins.len() as f64
}

#[tokio::test]
async fn every_paired_modem_shows_the_sound_of_its_own_input() {
    for driver in [ModemDriver::Data2g, ModemDriver::VaraHf, ModemDriver::Xara, ModemDriver::Aether] {
        shows_the_sound(driver, SpectrumSource::Auto).await;
    }
}

#[tokio::test]
async fn every_paired_modem_shows_the_sound_of_the_chosen_input() {
    for driver in [ModemDriver::Data2g, ModemDriver::VaraHf, ModemDriver::Xara, ModemDriver::Aether] {
        shows_the_sound(driver, SpectrumSource::Input { name: "Line 1".into() }).await;
    }
}

async fn shows_the_sound(driver: ModemDriver, source: SpectrumSource) {
    let (sound, slot) = inputs();
    let m = modem_showing(driver, OPENED, source, Some(sound)).await;
    let feed = || {
        if let Some(tx) = slot.lock().unwrap().as_ref() {
            let _ = tx.try_send(Ok(tone(1500.0, 0.1, RATE, RATE as usize / 5)));
        }
    };
    let hz = loudest(&m.app, feed).await;
    assert!((hz - 1500.0).abs() < 8.0, "{driver:?}: {hz} Hz");
    let view = link(&m.app, "up", up).await;
    // Only the sound is known: Mercury's own readings stay empty, and the
    // app offers no settings of a modem that takes none.
    assert_eq!((view.audio, view.tx_mode, view.listen_mode), (None, None, None), "{driver:?}");

    // The input goes away: said, and the last picture is not left standing.
    let gone = slot.lock().unwrap().take().unwrap();
    gone.send(Err("the sound input was unplugged".into())).await.unwrap();
    link(&m.app, "lost", |l| matches!(l, TelemetryLinkView::Lost { reason, .. } if reason.contains("unplugged"))).await;
    assert!(m.app.h.spectrum().borrow().is_none(), "{driver:?}");
    // It comes back by itself, and the modem was never disturbed.
    link(&m.app, "back", |l| {
        feed();
        up(l)
    })
    .await;
    assert_eq!(snapshot(&m.app.h).await.modem, ModemState::Listening);
}

#[tokio::test]
async fn an_input_that_cannot_open_leaves_the_modem_working() {
    let missing = || SpectrumSource::Input { name: "Line 2".into() };
    for (sound, why) in [(Some(inputs().0), "Line 2 was not found"), (None, "cannot open a sound input")] {
        let m = modem_showing(ModemDriver::VaraHf, OPENED, missing(), sound).await;
        link(&m.app, "lost", |l| matches!(l, TelemetryLinkView::Lost { reason, .. } if reason.contains(why))).await;
        assert_eq!(snapshot(&m.app.h).await.modem, ModemState::Listening);
    }
}

#[tokio::test]
async fn no_spectrum_is_shown_when_none_is_wanted() {
    let m = modem_showing(ModemDriver::Data2g, OPENED, SpectrumSource::Off, Some(inputs().0)).await;
    assert_eq!(snapshot(&m.app.h).await.telemetry.link, TelemetryLinkView::Unconfigured);
}

#[tokio::test]
async fn xaras_own_page_gives_its_spectrum_and_modes() {
    let ws = FakeWs::start().await;
    ws.set_hello(
        vec![r#"{"t":"waterfall","row":1,"span":3000,"bins":512,"floor":-130,"step":0.5,"rate":11.7}"#.into()],
    );
    let status = |peer: &str| {
        format!(r#"{{"t":"status","peer":"{peer}","bitrate":{{"tx":true,"modulation":"QPSK","level":7}}}}"#)
    };
    ws.set_status(Some(&status("K1ABC")));
    let port = ws.url.trim_end_matches("/websocket").rsplit(':').next().unwrap().parse().unwrap();
    let m = modem_showing(ModemDriver::Xara, OPENED, SpectrumSource::Modem { port }, None).await;
    view(&m.app, "in QPSK", |t| up(&t.link) && t.tx_mode.as_deref() == Some("QPSK")).await;
    let mut row = vec![1, 0, 0, 2];
    row.extend((0..512).map(|i| if i == 256 { 200u8 } else { 40 }));
    let hz = loudest(&m.app, || ws.send_binary(row.clone())).await;
    assert_eq!(hz, 1500.0);
    ws.send_text(status(""));
    view(&m.app, "without a mode", |t| t.tx_mode.is_none()).await;
    // XARA is asked for its spectrum and nothing else, ever.
    assert_eq!(ws.received(), ["WATERFALL ON"]);
    drop(ws);
    link(&m.app, "lost", |l| matches!(l, TelemetryLinkView::Lost { .. })).await;
    assert!(m.app.h.spectrum().borrow().is_none());
    assert_eq!(snapshot(&m.app.h).await.modem, ModemState::Listening);
}

/// A real XARA with a steady tone on its input. `ION_XARA_PORTS` holds its
/// control, KISS and page ports, `ION_XARA_TONE` the tone's pitch.
#[tokio::test]
#[ignore = "requires a XARA host with a tone on its sound input"]
async fn a_real_xara_shows_the_tone_it_hears() {
    let ports = std::env::var("ION_XARA_PORTS").expect("ION_XARA_PORTS: control,kiss,page");
    let ports: Vec<u16> = ports.split(',').map(|p| p.parse().unwrap()).collect();
    let tone: f64 = std::env::var("ION_XARA_TONE").expect("ION_XARA_TONE: its pitch in Hz").parse().unwrap();
    let mut p = StationProfile::new_existing("K1ABC");
    p.modem = ModemTarget::Xara {
        host: "127.0.0.1".into(),
        control_port: ports[0],
        kiss_port: ports[1],
        spectrum: SpectrumSource::Modem { port: ports[2] },
    };
    let root = tempfile::tempdir().unwrap();
    let app = start(&root.path().join("app.db"), root.path(), Some(p)).await;
    link(&app, "up", up).await;
    let hz = loudest(&app, || ()).await;
    eprintln!("loudest at {hz} Hz");
    assert!((hz - tone).abs() < 12.0);
}
