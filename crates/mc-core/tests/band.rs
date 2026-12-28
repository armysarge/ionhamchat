//! The Band page's picture from the core: the IC-7300's own spectrum, the same
//! with every modem, on the line that also tunes the radio.
#![cfg(unix)]

mod common;
#[path = "common/modems.rs"]
mod modems;

use mc_core::app::{
    spawn_app, AppCommand, AppHandle, AppOptions, BandFeed, BandPicture, BandState, CommandOk, FreqControl, RigChange,
    RigConfig, RigLinkView, RigView,
};
use mc_core::profile::StationProfile;
use mc_storage::Store;
use mercury_adapter::cat::fake_icom::{power_on, Icom};
use mercury_adapter::fake_rig::listen_addr;
use mercury_adapter::ModemDriver;

async fn station(driver: ModemDriver, port: &str) -> AppHandle {
    let h = spawn_app(
        Store::open_in_memory().unwrap(),
        AppOptions { managed_listen: Some(listen_addr()), ..AppOptions::default() },
    );
    let mut profile = StationProfile::new_existing("ZS6ABC");
    // Nothing listens there: the radio's picture does not wait for a modem.
    profile.modem = modems::target(driver, listen_addr().port());
    let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile }).await.unwrap() else { panic!() };
    h.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
    set(&h, 115_200, port, 0).await;
    h
}

async fn set(h: &AppHandle, baud: u32, port: &str, offset_hz: i32) {
    let mut config = RigConfig { freq_control: FreqControl::CatFile, offset_hz, ..RigConfig::default() };
    config.cat.radio = "Icom IC-7300".into();
    config.cat.serial_port = port.into();
    config.cat.baud = baud;
    h.call(AppCommand::SetRigConfig { config }).await.unwrap();
}

async fn rig(h: &AppHandle) -> RigView {
    let CommandOk::Snapshot(s) = h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
    *s.rig
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_is_offered_only_for_a_radio_that_has_a_spectrum() {
    let h = station(ModemDriver::Mercury, "/dev/none").await;
    assert!(rig(&h).await.band_scope);
    set(&h, 19_200, "/dev/none", 0).await;
    assert!(rig(&h).await.band_scope, "the page says how to change the speed");
    let mut config = RigConfig { freq_control: FreqControl::CatFile, ..RigConfig::default() };
    config.cat.radio = "Xiegu G90".into();
    config.cat.serial_port = "/dev/none".into();
    h.call(AppCommand::SetRigConfig { config: config.clone() }).await.unwrap();
    assert!(!rig(&h).await.band_scope);
    config.freq_control = FreqControl::Flrig;
    h.call(AppCommand::SetRigConfig { config }).await.unwrap();
    assert!(!rig(&h).await.band_scope);
}

async fn until(feed: &mut BandFeed, what: &str, pred: impl Fn(&BandPicture) -> bool) -> BandPicture {
    let wait = async {
        loop {
            let p = feed.picture();
            if pred(&p) {
                return p;
            }
            assert!(feed.changed().await);
        }
    };
    tokio::time::timeout(common::secs(15), wait).await.unwrap_or_else(|_| panic!("never {what}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_radios_own_spectrum_is_there_with_every_modem() {
    for driver in
        [ModemDriver::Mercury, ModemDriver::VaraHf, ModemDriver::Xara, ModemDriver::Data2g, ModemDriver::Aether]
    {
        let (port, radio, _power) = power_on(Icom::default()).unwrap();
        let h = station(driver, &port).await;
        let mut feed = h.band();
        assert_eq!(feed.picture().state, BandState::Off, "{driver:?}");
        assert!(rig(&h).await.band_scope, "{driver:?}: the page is offered");
        let looking = feed.view();
        let p = until(&mut feed, "a picture", |p| !p.points.is_empty()).await;
        assert_eq!((p.low_hz, p.high_hz, p.points.len()), (14_006_500, 14_206_500, 950), "{driver:?}");
        assert!(p.points.contains("78"), "the signal in the middle, 120 of 160");

        // Narrower, then a click on a signal: the radio goes there.
        h.call(AppCommand::SetBandSpan { hz: 25_000 }).await.unwrap();
        until(&mut feed, "narrower", |p| p.high_hz - p.low_hz == 50_000).await;
        assert!(h.call(AppCommand::SetBandSpan { hz: 3_000 }).await.is_err());
        let end = tokio::time::Instant::now() + common::secs(10);
        loop {
            let CommandOk::Snapshot(s) = h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
            if s.rig.link == RigLinkView::Up {
                break;
            }
            assert!(tokio::time::Instant::now() < end, "{:?}", s.rig.link);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        h.call(AppCommand::RigSet { change: RigChange::Frequency { hz: 14_098_000 } }).await.unwrap();
        until(&mut feed, "the new frequency", |p| p.low_hz == 14_098_000 + 1_500 - 25_000).await;

        drop(looking);
        until(&mut feed, "off", |p| p.state == BandState::Off).await;
        let r = radio.lock().unwrap().clone();
        assert!(!r.sending && !r.scope_on && r.span_hz == 100_000 && r.mode == 1, "{driver:?}: {r:?}");
        assert!(h.call(AppCommand::SetBandSpan { hz: 25_000 }).await.is_err(), "nothing to change");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_comes_back_after_the_settings_change_and_shows_the_offset() {
    let (port, _radio, _power) = power_on(Icom::default()).unwrap();
    let h = station(ModemDriver::Mercury, &port).await;
    let mut feed = h.band();
    let _looking = feed.view();
    until(&mut feed, "a picture", |p| p.low_hz == 14_006_500).await;
    set(&h, 57_600, &port, 0).await;
    let p = until(&mut feed, "too slow", |p| p.state == BandState::TooSlow).await;
    assert!(p.points.is_empty());
    // A transverter: the page shows the frequencies the rest of the app shows.
    set(&h, 115_200, &port, 1_000_000).await;
    until(&mut feed, "a picture with the offset", |p| p.low_hz == 15_006_500).await;
}
