//! The timer over a server stall: the client's ticks heard while the server is stuck in a tick, or
//! just after, are no sped-up client.
use super::*;
use horizon_anticheat::{Check, Config};
use std::time::{Duration, Instant};

/// The timer's level after the client's `ticks` tick ends are heard `stall_ms` into a server tick.
fn level_after(stall_ms: u64, ticks: usize) -> f32 {
    let (mut hub, _rx) = hub_with_a_guest();
    hub.set_anticheat(anticheat(Config {
        log: String::new(),
        strikes: String::new(),
        ..Config::default()
    }));
    let mut events = Vec::new();
    hub.anticheat_tick(20.0);
    anticheat_mut(&mut hub).last_tick = Instant::now().checked_sub(Duration::from_millis(stall_ms));
    for _ in 0..ticks {
        hub.anticheat_tick_end(0, &mut events);
    }
    let config = anticheat_ref(&hub).config.clone();
    anticheat_state(&hub.guests[0]).vl(&config, Check::Timer, hub.ticks)
}

#[test]
fn the_ticks_a_client_sent_through_a_server_stall_are_not_flagged() {
    // 37 ticks in one server tick is 1.85 s of play: flagged when the tick was a moment ago...
    assert!(level_after(0, 37) > 0.0);
    // ...not when the server was stuck in it for 1.8 s, as on the 12-10 autosaves.
    assert_eq!(level_after(1800, 37), 0.0);
}
