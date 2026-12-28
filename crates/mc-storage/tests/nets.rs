//! Nets in the station's store.

use mc_storage::{NetRow, Store};

fn net(n: u32, closed: bool) -> NetRow {
    let at = format!("2027-01-01T00:{:02}:{:02}.000Z", n / 60, n % 60);
    NetRow { id: 0, closed_utc: closed.then(|| at.clone()), opened_utc: at, data: format!("{{\"n\":{n}}}") }
}

#[test]
fn a_net_is_written_changed_and_removed() {
    let mut s = Store::open_in_memory().unwrap();
    let id = s.net_save(&net(1, false)).unwrap();
    let changed = NetRow { id, ..net(1, true) };
    assert_eq!(s.net_save(&changed).unwrap(), id);
    assert_eq!(s.net(id).unwrap(), Some(changed));
    assert!(s.net_delete(id).unwrap() && !s.net_delete(id).unwrap());
    assert_eq!(s.net(id).unwrap(), None);
}

#[test]
fn a_hundred_ended_nets_are_kept_and_every_running_one() {
    let mut s = Store::open_in_memory().unwrap();
    let running = s.net_save(&net(0, false)).unwrap();
    for n in 1..=105 {
        s.net_save(&net(n, true)).unwrap();
    }
    let kept = s.nets().unwrap();
    assert_eq!(kept.len(), 101);
    assert_eq!(kept[0].data, "{\"n\":105}", "the latest first");
    assert_eq!(kept.last().unwrap().id, running);
    assert_eq!(kept[99].data, "{\"n\":6}");
}
