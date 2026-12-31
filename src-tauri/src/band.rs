//! The Band page's picture, on its way to the window: the radio's own spectrum,
//! at most 5 times a second, on an event channel of its own. The radio sends it
//! only while the page is on the screen.

use mc_core::app::{BandFeed, BandPicture};
use std::time::Duration;
use tokio::sync::watch;

pub const CHANNEL: &str = "mc://band";
pub const MIN_INTERVAL: Duration = Duration::from_millis(200);

/// Hand each new picture to `sink` while `visible`; the state first, at once.
pub async fn forward(mut feed: BandFeed, mut visible: watch::Receiver<bool>, mut sink: impl FnMut(BandPicture)) {
    loop {
        if visible.wait_for(|v| *v).await.is_err() {
            return;
        }
        let _looking = feed.view();
        while *visible.borrow_and_update() {
            sink(feed.picture());
            tokio::time::sleep(MIN_INTERVAL).await;
            tokio::select! {
                changed = visible.changed() => if changed.is_err() { return },
                more = feed.changed() => if !more { return },
            }
        }
    }
}
