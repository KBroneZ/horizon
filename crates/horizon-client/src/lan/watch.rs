//! The hook a dedicated server's anticheat fills (docs/anticheat.md): the hub tells a [`Watch`] what
//! players send (moves, attacks, swings, the ends of their client ticks) and the movement replay's
//! results, and the watch may drop an action, send the player back, kick or ban. The engine has no
//! checks of its own; the dedicated server sets the platform's (`horizon-anticheat`, its `hub` feature)
//! from `server.toml`. Without a watch (the default, and every LAN world) the
//! hub calls nothing and does exactly what vanilla's server does.
//!
//! The engine keeps the movement record the replay plays again (`recording.rs`): it records while the
//! watch asks for it ([`Watch::records`]).
use super::guest::Guest;
use super::hub::{HostEvent, Hub, TickCtx};
use super::prediction::{MoveBoundary, Over};
use super::recorder::Recorder;
use std::any::Any;

/// How the watch refused a claim of the ground ([`Watch::ground`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroundRefusal {
    /// Flagged and dropped.
    Dropped,
    /// Dropped without a flag: the same claim again, standing still where one was dropped, or one
    /// made before the client could hear the blocks under it (`Hub::ghost_grace`). The move counts
    /// toward vanilla's floating kick and the client is told the blocks under it, as for a claim
    /// that stands.
    Again,
    /// Flagged, and the player kicked: the move is refused.
    Kicked,
}

/// The anticheat's checks, called by the hub with itself (the watch taken out of it for the call).
/// `i` is the guest's index in `hub.guests`.
pub trait Watch: Send + Sync {
    /// Whether the hub records the players' client ticks for the movement replay.
    fn records(&self) -> bool;
    /// How far, in blocks, a replayed tick may land from where the client said it went.
    fn tolerance(&self) -> f64;
    /// How far over the replay a tick may move in a client tick before it is gross (`blatant`).
    fn blatant_tolerance(&self) -> f64 {
        f64::INFINITY
    }
    /// `[anticheat] lenient_floating`: a mount resting on a solid entity never floats.
    fn lenient_floating(&self) -> bool {
        false
    }
    /// A guest admitted: one that left within the lag-credit window comes back with its credit.
    fn admitted(&mut self, _guest: &mut Guest, _now: u64) {}
    /// Keeps the backlog credit of a guest that left, for its reconnect.
    fn keep_lag_credit(&mut self, _guest: &Guest, _now: u64) {}
    /// The game dropped guest `conn`'s replay for a new player.
    fn replay_dropped(&mut self, _conn: u32) {}
    /// Rejects a reconnecting `conn` still inside its escalating kick cooldown.
    fn reject_cooldown(&mut self, _hub: &mut Hub, _conn: u32, _uuid: u128) -> bool {
        false
    }
    /// A move the engine's own speed check refused as gross: whether the watch handles it (flags
    /// it), so the engine need not resend the teleport itself.
    fn blatant_move(
        &mut self,
        _hub: &mut Hub,
        _i: usize,
        _detail: &str,
        _events: &mut Vec<HostEvent>,
    ) -> bool {
        false
    }
    /// The flag-window recorder, when the watch keeps one and it is on.
    fn recorder(&mut self) -> Option<&mut Recorder> {
        None
    }
    /// [`Watch::recorder`], read.
    fn recorder_ref(&self) -> Option<&Recorder> {
        None
    }
    /// Takes the recorder out (the game borrows the hub around its use).
    fn take_recorder(&mut self) -> Option<Box<Recorder>> {
        None
    }
    /// Puts a taken recorder back.
    fn put_recorder(&mut self, _recorder: Option<Box<Recorder>>) {}
    /// This watch as `Any`, for the hub's tests to reach its concrete state.
    fn as_any(&self) -> &dyn Any;
    /// [`Watch::as_any`], mutable.
    fn as_any_mut(&mut self) -> &mut dyn Any;
    /// The start of a server tick, at `tick_rate` ticks a second.
    fn tick(&mut self, hub: &mut Hub, tick_rate: f32);
    /// ServerboundClientTickEndPacket: one client tick spent (after the hub recorded it).
    fn tick_end(&mut self, hub: &mut Hub, i: usize, events: &mut Vec<HostEvent>);
    /// ServerboundAttackPacket on entity `target`: whether the attack is dropped.
    fn attack(&mut self, hub: &mut Hub, i: usize, target: i32, events: &mut Vec<HostEvent>)
    -> bool;
    /// ServerboundPunchPacket: the arm swung.
    fn swing(&mut self, hub: &mut Hub, i: usize);
    /// A move that says it ends on the ground at `to` (`stands`: something below stopped it): None
    /// when the claim stands or isn't judged, else how it was refused.
    #[allow(clippy::too_many_arguments)]
    fn ground(
        &mut self,
        hub: &mut Hub,
        i: usize,
        to: [f64; 3],
        stands: bool,
        ctx: &TickCtx,
        events: &mut Vec<HostEvent>,
    ) -> Option<GroundRefusal>;
    /// The replay found guest `conn`'s ticks that landed off by more than [`Watch::tolerance`]
    /// (or gross by more than [`Watch::blatant_tolerance`], anchored at `blatant_boundary`); a
    /// setback sends the player to `agreed`, where its moves last agreed. `dimension` and `using`
    /// say what the log line is about. What to log.
    #[allow(clippy::too_many_arguments)]
    fn prediction(
        &mut self,
        hub: &mut Hub,
        conn: u32,
        over: &Over,
        agreed: [f64; 3],
        blatant_boundary: Option<MoveBoundary>,
        dimension: &str,
        using: &str,
    ) -> Vec<HostEvent>;
}

impl Hub {
    /// Turn the anticheat on (`Some`) or off.
    pub fn set_anticheat(&mut self, watch: Option<Box<dyn Watch>>) {
        self.anticheat = watch;
    }

    /// Calls the watch with the hub, if there is one; `off` without.
    fn watch<R>(&mut self, off: R, call: impl FnOnce(&mut dyn Watch, &mut Hub) -> R) -> R {
        let Some(mut watch) = self.anticheat.take() else {
            return off;
        };
        let result = call(watch.as_mut(), self);
        self.anticheat = Some(watch);
        result
    }

    /// The start of a server tick.
    pub(super) fn anticheat_tick(&mut self, tick_rate: f32) {
        self.watch((), |w, hub| w.tick(hub, tick_rate));
    }

    /// ServerboundClientTickEndPacket: the record's tick ends, then the watch hears it.
    pub(super) fn anticheat_tick_end(&mut self, i: usize, events: &mut Vec<HostEvent>) {
        if self.anticheat.is_none() {
            return;
        }
        if self.recording() {
            self.guests.update(i, |g| {
                let (input, sprinting) = (g.input, g.client_sprinting);
                g.record.get_or_insert_default().tick_end(input, sprinting);
            });
        }
        self.watch((), |w, hub| w.tick_end(hub, i, events));
    }

    /// ServerboundAttackPacket on entity `target`: whether the watch drops the attack.
    pub(super) fn anticheat_attack(
        &mut self,
        i: usize,
        target: i32,
        events: &mut Vec<HostEvent>,
    ) -> bool {
        self.watch(false, |w, hub| w.attack(hub, i, target, events))
    }

    /// ServerboundPunchPacket: the arm swung.
    pub(super) fn anticheat_swing(&mut self, i: usize) {
        self.watch((), |w, hub| w.swing(hub, i));
    }

    /// [`Watch::ground`] for a move from guest `i` claiming the ground at `to`.
    pub(super) fn anticheat_ground(
        &mut self,
        i: usize,
        to: [f64; 3],
        stands: bool,
        ctx: &TickCtx,
        events: &mut Vec<HostEvent>,
    ) -> Option<GroundRefusal> {
        self.watch(None, |w, hub| w.ground(hub, i, to, stands, ctx, events))
    }

    /// How far a replayed tick may land from the client's; infinite without a watch.
    pub fn prediction_tolerance(&self) -> f64 {
        self.anticheat
            .as_deref()
            .map_or(f64::INFINITY, |w| w.tolerance())
    }

    /// How far over the replay a tick may move in a client tick before it is gross; infinite
    /// without a watch.
    pub fn blatant_tolerance(&self) -> f64 {
        self.anticheat
            .as_deref()
            .map_or(f64::INFINITY, |w| w.blatant_tolerance())
    }

    /// `[anticheat] lenient_floating`; false without a watch.
    pub fn anticheat_lenient_floating(&self) -> bool {
        self.anticheat
            .as_deref()
            .is_some_and(|w| w.lenient_floating())
    }

    /// A guest admitted: its watch may restore the lag credit it left with.
    pub(super) fn anticheat_admitted(&mut self, guest: &mut Guest) {
        let now = self.ticks;
        self.watch((), |w, _hub| w.admitted(guest, now));
    }

    /// Keeps the backlog credit of guest `g`, which left at this tick.
    pub(super) fn anticheat_keep_lag_credit(&mut self, guest: &Guest) {
        let now = self.ticks;
        self.watch((), |w, _hub| w.keep_lag_credit(guest, now));
    }

    /// The game dropped guest `conn`'s replay for a new player.
    pub(super) fn anticheat_replay_dropped(&mut self, conn: u32) {
        self.watch((), |w, _hub| w.replay_dropped(conn));
    }

    /// The flag-window recorder, when the watch keeps one.
    pub fn anticheat_recorder(&mut self) -> Option<&mut Recorder> {
        let watch = self.anticheat.as_deref_mut()?;
        watch.recorder()
    }

    /// [`Hub::anticheat_recorder`], read.
    pub fn anticheat_recorder_ref(&self) -> Option<&Recorder> {
        self.anticheat.as_deref().and_then(|w| w.recorder_ref())
    }

    /// Takes the recorder out, to use it around borrows of the hub.
    pub fn take_anticheat_recorder(&mut self) -> Option<Box<Recorder>> {
        let watch = self.anticheat.as_deref_mut()?;
        watch.take_recorder()
    }

    /// Puts a taken recorder back.
    pub fn put_anticheat_recorder(&mut self, recorder: Option<Box<Recorder>>) {
        if let Some(watch) = self.anticheat.as_deref_mut() {
            watch.put_recorder(recorder);
        }
    }

    /// A move the engine's own speed check refused as gross: the watch flags it if it acts on it.
    pub(super) fn anticheat_blatant_move(
        &mut self,
        i: usize,
        detail: &str,
        events: &mut Vec<HostEvent>,
    ) -> bool {
        self.watch(false, |w, hub| w.blatant_move(hub, i, detail, events))
    }

    /// Rejects a reconnecting `conn` still inside its escalating anticheat kick cooldown.
    pub fn anticheat_reject_cooldown(&mut self, conn: u32, uuid: u128) -> bool {
        self.watch(false, |w, hub| w.reject_cooldown(hub, conn, uuid))
    }

    /// The replay's ticks of guest `conn` that landed off: the watch flags them.
    #[allow(clippy::too_many_arguments)]
    pub fn anticheat_prediction(
        &mut self,
        conn: u32,
        over: &Over,
        agreed: [f64; 3],
        blatant_boundary: Option<MoveBoundary>,
        dimension: &str,
        using: &str,
    ) -> Vec<HostEvent> {
        self.watch(Vec::new(), |w, hub| {
            w.prediction(hub, conn, over, agreed, blatant_boundary, dimension, using)
        })
    }

    /// Disconnects `conn` for the anticheat.
    pub fn anticheat_kick(&mut self, conn: u32) {
        let reason = horizon_core::nbt::Tag::compound([
            (
                "text",
                horizon_core::nbt::Tag::String("Kicked by the server's anticheat".into()),
            ),
            ("color", horizon_core::nbt::Tag::String("white".into())),
        ]);
        self.kick(conn, reason);
    }
}
