//! A2 Busy: BUSYDETECT ON/OFF is acknowledged; with it on, a peer's
//! transmission gives BUSY ON, and its end gives BUSY OFF (real Mercury only:
//! the fake has no channel). MercuryChat waits for that BUSY OFF before it
//! transmits, so a Mercury that stopped sending it would hold every send.
//!
//! The detector's four settings (Rhizomatica/mercury#781) are each taken in
//! their range and refused outside it, and the threshold and the hysteresis
//! are kept 6 dB apart. Mercury 1.9.28 has none of them: these need the
//! release after it.

use mercury_adapter::{Ack, Attachment, Bandwidth, BusySettings, Command, ControlEvent};
use mercury_contract::{attach, contract, next_event, Tag};

/// Send each command and check its answer.
async fn answers(a: &Attachment, cases: impl IntoIterator<Item = (Command, Ack)>) {
    for (cmd, want) in cases {
        assert_eq!(a.client.command(&cmd).await, Ok(want), "{cmd:?}");
    }
}

/// Mercury's defaults again, from whatever the last contract left.
async fn defaults(a: &Attachment) {
    let b = BusySettings::default();
    answers(a, [(Command::BusyThreshold(40), Ack::Ok)]).await;
    answers(a, b.level_orders()[1].clone().into_iter().chain(b.times()).map(|c| (c, Ack::Ok))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn busydetect_toggles() {
    contract("busydetect_toggles", Tag::Both, |t| async move {
        let a = attach(&t.a, &t).await;
        assert_eq!(a.client.command(&Command::BusyDetect(true)).await, Ok(Ack::Ok));
        assert_eq!(a.client.command(&Command::BusyDetect(false)).await, Ok(Ack::Ok));
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_while_peer_transmits() {
    contract("busy_while_peer_transmits", Tag::RealOnly, |t| async move {
        let mut a = attach(&t.a, &t).await;
        let b = attach(&t.b, &t).await;
        assert_eq!(a.client.command(&Command::BusyDetect(true)).await, Ok(Ack::Ok));
        // The detector measures its noise floor first.
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let cq = Command::CqFrame { source: t.b.call.clone(), bw: Bandwidth::Bw2300 };
        assert_eq!(b.client.command(&cq).await, Ok(Ack::Ok));
        next_event(&mut a, t.arq_timeout(), "BUSY ON", |e| *e == ControlEvent::Busy(true)).await;
        next_event(&mut a, t.arq_timeout(), "BUSY OFF", |e| *e == ControlEvent::Busy(false)).await;
        assert_eq!(a.client.command(&Command::BusyDetect(false)).await, Ok(Ack::Ok));
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_threshold_is_taken_and_bounded() {
    contract("busy_threshold_is_taken_and_bounded", Tag::Both, |t| async move {
        use Command::BusyThreshold as T;
        let a = attach(&t.a, &t).await;
        defaults(&a).await;
        // Over the default hysteresis of 3, 9 dB is the lowest.
        answers(&a, [(T(14), Ack::Ok), (T(9), Ack::Ok), (T(8), Ack::Wrong), (T(40), Ack::Ok), (T(41), Ack::Wrong)])
            .await;
        defaults(&a).await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_hysteresis_is_taken_and_bounded() {
    contract("busy_hysteresis_is_taken_and_bounded", Tag::Both, |t| async move {
        use Command::BusyHysteresis as H;
        let a = attach(&t.a, &t).await;
        defaults(&a).await;
        // Under the default threshold of 10, 4 dB is the most.
        answers(&a, [(H(0), Ack::Ok), (H(4), Ack::Ok), (H(5), Ack::Wrong)]).await;
        answers(&a, [(Command::BusyThreshold(40), Ack::Ok), (H(20), Ack::Ok), (H(21), Ack::Wrong)]).await;
        defaults(&a).await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_debounce_is_taken_and_bounded() {
    contract("busy_debounce_is_taken_and_bounded", Tag::Both, |t| async move {
        use Command::BusyDebounce as D;
        let a = attach(&t.a, &t).await;
        answers(&a, [(D(0), Ack::Ok), (D(5000), Ack::Ok), (D(5001), Ack::Wrong)]).await;
        defaults(&a).await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_hang_is_taken_and_bounded() {
    contract("busy_hang_is_taken_and_bounded", Tag::Both, |t| async move {
        use Command::BusyHang as H;
        let a = attach(&t.a, &t).await;
        answers(&a, [(H(0), Ack::Ok), (H(10_000), Ack::Ok), (H(10_001), Ack::Wrong)]).await;
        defaults(&a).await;
    })
    .await;
}

/// The order IonHamChat relies on: from 10 and 3, lowering both is refused
/// threshold first and taken hysteresis first; raising both, the reverse. A
/// refused command leaves the setting as it was.
#[tokio::test(flavor = "multi_thread")]
async fn busy_levels_keep_six_db_in_the_right_order() {
    contract("busy_levels_keep_six_db_in_the_right_order", Tag::Both, |t| async move {
        use Command::{BusyHysteresis as H, BusyThreshold as T};
        let a = attach(&t.a, &t).await;
        defaults(&a).await;
        answers(&a, [(T(8), Ack::Wrong), (H(2), Ack::Ok), (T(8), Ack::Ok)]).await;
        answers(&a, [(H(10), Ack::Wrong), (T(16), Ack::Ok), (H(10), Ack::Ok)]).await;
        defaults(&a).await;
    })
    .await;
}
