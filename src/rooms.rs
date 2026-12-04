//! In-memory rooms: who is in each one and how to reach them.

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use tokio::sync::mpsc;

/// Room size when `MAX_PEERS` is not set. In a mesh, whoever shares encodes
/// once per viewer, so much bigger rooms would need a media server (SFU).
pub const DEFAULT_MAX_PEERS: usize = 12;

/// Rooms open at once on the whole server.
pub const DEFAULT_MAX_ROOMS: usize = 1000;
/// Messages waiting for one participant.
pub const QUEUE: usize = 256;
/// How long a participant who was already in a room may reconnect after a brief
/// drop even if the owner locked the room in the meantime.
const RECONNECT_GRACE: Duration = Duration::from_secs(60);

/// Outcome of relaying a peer-to-peer message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relay {
    Delivered,
    Missing,
    /// The recipient's queue is full: the message was dropped without kicking
    /// the recipient, so the sender can be penalized if it is flooding.
    TargetFull,
}

/// Sends text messages to one participant's WebSocket task.
pub type Tx = mpsc::Sender<String>;
pub type Rx = mpsc::Receiver<String>;

/// A participant's queue: the sending half goes in the room, the other to its task.
pub fn queue() -> (Tx, Rx) {
    mpsc::channel(QUEUE)
}

#[derive(Default)]
struct Room {
    next_id: u32,
    peers: HashMap<u32, Tx>,
    /// Owner key (hash) of whoever opened the room (#151). Memory only, gone
    /// with the room.
    owner_key: Option<String>,
    /// The connected participant holding the owner key, if any.
    owner: Option<u32>,
    /// Locked: only the owner may come in; who is already here stays.
    locked: bool,
    /// Each participant's key (hash), to keep someone kicked out.
    keys: HashMap<u32, String>,
    /// Stable user/device identity across all rooms: at most one active call
    /// per person (joining another room replaces the old connection).
    sessions: HashMap<u32, String>,
    /// The nick each participant of a group room gave on entering (#198), so
    /// the group shows who is in each room. Memory only, like everything here.
    nicks: HashMap<u32, String>,
    /// Each participant's IP while in this room (memory only, never logged).
    ips: HashMap<u32, IpAddr>,
    kicked: HashSet<String>,
    kicked_ips: HashSet<IpAddr>,
    /// Participants who left normally may briefly reconnect to a locked room.
    reconnect_until: HashMap<String, Instant>,
}

/// All rooms, shared between connections. Cloning only clones the `Arc`.
#[derive(Clone)]
pub struct Rooms {
    rooms: Arc<Mutex<HashMap<String, Room>>>,
    max_peers: usize,
    max_rooms: usize,
}

impl Default for Rooms {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_PEERS)
    }
}

/// Outcome of trying to enter a room.
#[derive(Debug, PartialEq)]
pub enum Join {
    /// Entered as participant `id`; `others` were already in the room.
    Joined {
        id: u32,
        others: Vec<u32>,
    },
    Full,
    /// Too many rooms on the server: no new one can open now.
    ServerFull,
    /// The owner locked the room.
    Locked,
    /// The owner kicked this key out of the room.
    Kicked,
}

/// What the owner may do (#151).
#[derive(Debug, PartialEq)]
pub enum Admin {
    Kick(u32),
    Lock(bool),
}

impl Rooms {
    pub fn new(max_peers: usize) -> Self {
        Self::with_max_rooms(max_peers, DEFAULT_MAX_ROOMS)
    }

    pub fn with_max_rooms(max_peers: usize, max_rooms: usize) -> Self {
        Self {
            rooms: Arc::default(),
            max_peers,
            max_rooms,
        }
    }

    pub fn max_peers(&self) -> usize {
        self.max_peers
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Room>> {
        // Every change under the lock is a single insert/remove, so a panic
        // elsewhere can't leave the map half-updated: just keep using it.
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a participant to the room (creating the room if needed) and tells
    /// the others about it.
    #[cfg(test)]
    pub fn join(&self, room_id: &str, tx: Tx) -> Join {
        self.join_as(room_id, tx, None)
    }

    /// Like `join`, with the browser's owner key for this room (its hash):
    /// whoever opens the room owns it, and gets it back on reconnecting.
    #[cfg(test)]
    pub fn join_as(&self, room_id: &str, tx: Tx, key: Option<String>) -> Join {
        self.enter(room_id, tx, key, None, None, None, None).0
    }

    pub fn join_as_from(
        &self,
        room_id: &str,
        tx: Tx,
        key: Option<String>,
        session: Option<String>,
        ip: IpAddr,
    ) -> (Join, Vec<(String, u32)>) {
        self.enter(room_id, tx, key, None, None, session, Some(ip))
    }

    /// A group room (#189): `key` is the member's, and the group's owner
    /// always owns the room, whoever opened it.
    #[cfg(test)]
    pub fn join_group(
        &self,
        room_id: &str,
        tx: Tx,
        key: String,
        owner: String,
        nick: Option<String>,
    ) -> Join {
        self.enter(room_id, tx, Some(key), Some(owner), nick, None, None)
            .0
    }

    #[allow(clippy::too_many_arguments)]
    pub fn join_group_from(
        &self,
        room_id: &str,
        tx: Tx,
        key: String,
        owner: String,
        nick: Option<String>,
        session: Option<String>,
        ip: IpAddr,
    ) -> (Join, Vec<(String, u32)>) {
        self.enter(room_id, tx, Some(key), Some(owner), nick, session, Some(ip))
    }

    #[allow(clippy::too_many_arguments)]
    fn enter(
        &self,
        room_id: &str,
        tx: Tx,
        key: Option<String>,
        fixed: Option<String>,
        nick: Option<String>,
        session: Option<String>,
        ip: Option<IpAddr>,
    ) -> (Join, Vec<(String, u32)>) {
        struct EvictedPeer {
            room_id: String,
            peer_id: u32,
            tx: Tx,
            remaining: Vec<(u32, Tx)>,
        }
        let now = Instant::now();
        let (id, others, count, owner_now, evictions) = {
            let mut rooms = self.lock();
            if !rooms.contains_key(room_id) && rooms.len() >= self.max_rooms {
                drop(rooms);
                println!("[limite] sala nova recusada: salas demais no servidor");
                return (Join::ServerFull, Vec::new());
            }
            // Validate access on the target room BEFORE evicting any previous call,
            // so a rejected join never knocks the user out of their current call.
            {
                let room = rooms.entry(room_id.to_owned()).or_default();
                room.reconnect_until.retain(|_, until| *until > now);
                if fixed.is_some() {
                    room.owner_key = fixed.clone();
                } else if room.peers.is_empty() {
                    room.owner_key = key.clone(); // opened it: owns it
                }
                let is_owner = key.is_some() && key == room.owner_key;
                let kicked_by_key = key.as_ref().is_some_and(|k| room.kicked.contains(k));
                let kicked_by_ip =
                    !is_owner && ip.is_some_and(|addr| room.kicked_ips.contains(&addr));
                if kicked_by_key || kicked_by_ip {
                    if room.peers.is_empty() {
                        rooms.remove(room_id);
                    }
                    drop(rooms);
                    return (Join::Kicked, Vec::new());
                }
                if room.locked && !is_owner {
                    let reconnecting = key.as_ref().is_some_and(|k| {
                        room.keys.values().any(|existing| existing == k)
                            || room.reconnect_until.remove(k).is_some()
                    });
                    if !reconnecting {
                        if room.peers.is_empty() {
                            rooms.remove(room_id);
                        }
                        drop(rooms);
                        println!("[sala {}] entrada recusada: sala trancada", short(room_id));
                        return (Join::Locked, Vec::new());
                    }
                }
                // Count how many existing slots in `room_id` belong to this same session
                // so reconnecting into a full room doesn't fail against our own old socket.
                let own_slots_here = session.as_ref().map_or(0, |s| {
                    room.sessions
                        .values()
                        .filter(|existing| *existing == s)
                        .count()
                });
                if room.peers.len().saturating_sub(own_slots_here) >= self.max_peers {
                    drop(rooms);
                    println!("[sala {}] entrada recusada: sala cheia", short(room_id));
                    return (Join::Full, Vec::new());
                }
            }

            // One active call per identity: evict any older socket for this same
            // account or device across all rooms before adding the new one.
            let mut evictions: Vec<EvictedPeer> = Vec::new();
            if let Some(ref sess) = session {
                let mut empty_rooms: Vec<String> = Vec::new();
                for (other_room_id, other_room) in rooms.iter_mut() {
                    let old_ids: Vec<u32> = other_room
                        .sessions
                        .iter()
                        .filter(|(_, s)| *s == sess)
                        .map(|(&pid, _)| pid)
                        .collect();
                    if old_ids.is_empty() {
                        continue;
                    }
                    for old_id in old_ids {
                        other_room.sessions.remove(&old_id);
                        other_room.keys.remove(&old_id);
                        other_room.nicks.remove(&old_id);
                        other_room.ips.remove(&old_id);
                        if other_room.owner == Some(old_id) {
                            other_room.owner = None;
                        }
                        if let Some(old_tx) = other_room.peers.remove(&old_id) {
                            let remaining: Vec<(u32, Tx)> = other_room
                                .peers
                                .iter()
                                .map(|(&pid, ptx)| (pid, ptx.clone()))
                                .collect();
                            evictions.push(EvictedPeer {
                                room_id: other_room_id.clone(),
                                peer_id: old_id,
                                tx: old_tx,
                                remaining,
                            });
                        }
                    }
                    if other_room.peers.is_empty() && other_room_id != room_id {
                        empty_rooms.push(other_room_id.clone());
                    }
                }
                for empty in empty_rooms {
                    rooms.remove(&empty);
                }
            }

            let room = rooms.entry(room_id.to_owned()).or_default();
            if fixed.is_some() {
                room.owner_key = fixed;
            } else if room.peers.is_empty() {
                room.owner_key = key.clone();
            }
            if let Some(k) = key.as_ref() {
                room.reconnect_until.remove(k);
            }
            let is_owner = key.is_some() && key == room.owner_key;
            room.next_id += 1;
            let id = room.next_id;
            let others: Vec<(u32, Tx)> = room
                .peers
                .iter()
                .map(|(&peer_id, peer_tx)| (peer_id, peer_tx.clone()))
                .collect();
            room.peers.insert(id, tx);
            if let Some(key) = key {
                room.keys.insert(id, key);
            }
            if let Some(sess) = session {
                room.sessions.insert(id, sess);
            }
            if let Some(nick) = nick {
                room.nicks.insert(id, nick);
            }
            if let Some(addr) = ip {
                room.ips.insert(id, addr);
            }
            let owner_now = is_owner && room.owner != Some(id);
            if is_owner {
                room.owner = Some(id);
            }
            (id, others, room.peers.len(), owner_now, evictions)
        };

        let mut evicted_ids = Vec::with_capacity(evictions.len());
        for evicted in evictions {
            let _ = evicted
                .tx
                .try_send(json!({ "type": "replaced" }).to_string());
            drop(evicted.tx);
            if !evicted.remaining.is_empty() {
                self.broadcast(
                    &evicted.room_id,
                    &evicted.remaining,
                    &json!({ "type": "peer-left", "id": evicted.peer_id }),
                );
                self.broadcast(
                    &evicted.room_id,
                    &evicted.remaining,
                    &self.state(&evicted.room_id),
                );
            }
            println!(
                "[sala {}] participante {} substituído por nova conexão",
                short(&evicted.room_id),
                evicted.peer_id
            );
            evicted_ids.push((evicted.room_id, evicted.peer_id));
        }

        // Sent before join() returns, hence before the newcomer's welcome and
        // before any offer it could send: the others always learn of it first.
        self.broadcast(
            room_id,
            &others,
            &json!({ "type": "peer-joined", "id": id }),
        );
        if owner_now {
            self.broadcast(room_id, &others, &self.state(room_id));
        }
        println!(
            "[sala {}] participante {id} entrou ({count}/{})",
            short(room_id),
            self.max_peers
        );
        (
            Join::Joined {
                id,
                others: others.into_iter().map(|(peer_id, _)| peer_id).collect(),
            },
            evicted_ids,
        )
    }

    /// `{"type": "room", "owner": id|null, "locked": bool}`.
    pub fn state(&self, room_id: &str) -> Value {
        let rooms = self.lock();
        let room = rooms.get(room_id);
        json!({
            "type": "room",
            "owner": room.and_then(|r| r.owner),
            "locked": room.is_some_and(|r| r.locked),
        })
    }

    /// An owner's command. Only the connected owner may; nobody kicks
    /// themselves. Returns whether it happened.
    pub fn admin(&self, room_id: &str, by: u32, action: Admin) -> bool {
        let (everyone, kicked) = {
            let mut rooms = self.lock();
            let Some(room) = rooms.get_mut(room_id) else {
                return false;
            };
            if room.owner != Some(by) {
                return false;
            }
            let kicked = match action {
                Admin::Lock(locked) => {
                    room.locked = locked;
                    None
                }
                Admin::Kick(target) => {
                    if target == by {
                        return false;
                    }
                    let Some(tx) = room.peers.remove(&target) else {
                        return false;
                    };
                    room.sessions.remove(&target);
                    room.nicks.remove(&target);
                    if let Some(key) = room.keys.remove(&target) {
                        room.reconnect_until.remove(&key);
                        room.kicked.insert(key);
                    }
                    if let Some(addr) = room.ips.remove(&target) {
                        room.kicked_ips.insert(addr);
                    }
                    Some((target, tx))
                }
            };
            let everyone: Vec<(u32, Tx)> = room
                .peers
                .iter()
                .map(|(&id, tx)| (id, tx.clone()))
                .collect();
            (everyone, kicked)
        };
        if let Some((target, tx)) = kicked {
            let _ = tx.try_send(json!({ "type": "kicked" }).to_string());
            drop(tx);
            self.broadcast(
                room_id,
                &everyone,
                &json!({ "type": "peer-left", "id": target }),
            );
            println!(
                "[sala {}] participante {target} expulso pelo dono",
                short(room_id)
            );
        } else {
            println!("[sala {}] dono mudou o trancamento", short(room_id));
        }
        self.broadcast(room_id, &everyone, &self.state(room_id));
        true
    }

    /// Ends a room (its group room was deleted): everyone gets `closed`.
    pub fn close(&self, room_id: &str) {
        let Some(room) = self.lock().remove(room_id) else {
            return;
        };
        for tx in room.peers.values() {
            let _ = tx.try_send(json!({ "type": "closed" }).to_string());
        }
        println!("[sala {}] fechada", short(room_id));
    }

    /// Sends out whoever is in the room with `key` (taken out of its group).
    pub fn remove_key(&self, room_id: &str, key: &str) {
        let (gone, everyone) = {
            let mut rooms = self.lock();
            let Some(room) = rooms.get_mut(room_id) else {
                return;
            };
            let ids: Vec<u32> = room
                .keys
                .iter()
                .filter(|(_, k)| *k == key)
                .map(|(&id, _)| id)
                .collect();
            let gone: Vec<(u32, Tx)> = ids
                .iter()
                .filter_map(|&id| {
                    room.sessions.remove(&id);
                    room.keys.remove(&id);
                    room.nicks.remove(&id);
                    room.ips.remove(&id);
                    if room.owner == Some(id) {
                        room.owner = None;
                    }
                    room.peers.remove(&id).map(|tx| (id, tx))
                })
                .collect();
            room.reconnect_until.remove(key);
            let everyone: Vec<(u32, Tx)> = room
                .peers
                .iter()
                .map(|(&id, tx)| (id, tx.clone()))
                .collect();
            if room.peers.is_empty() {
                rooms.remove(room_id);
            }
            (gone, everyone)
        };
        if gone.is_empty() {
            return;
        }
        for (id, tx) in gone {
            let _ = tx.try_send(json!({ "type": "kicked" }).to_string());
            drop(tx);
            if !everyone.is_empty() {
                self.broadcast(
                    room_id,
                    &everyone,
                    &json!({ "type": "peer-left", "id": id }),
                );
            }
        }
        if !everyone.is_empty() {
            self.broadcast(room_id, &everyone, &self.state(room_id));
        }
    }

    /// Who is in a room, in arrival order: (member key, nick) — what a group
    /// shows under each of its rooms (#198). Empty if the room doesn't exist.
    pub fn occupants(&self, room_id: &str) -> Vec<(Option<String>, String)> {
        let rooms = self.lock();
        let Some(room) = rooms.get(room_id) else {
            return Vec::new();
        };
        let mut ids: Vec<u32> = room.peers.keys().copied().collect();
        ids.sort_unstable();
        ids.into_iter()
            .map(|id| {
                let nick = room.nicks.get(&id).cloned().unwrap_or_default();
                (room.keys.get(&id).cloned(), nick)
            })
            .collect()
    }

    /// The member keys in any room right now: a group shows its members
    /// online while they are in a call, in it or in another group (#223).
    pub fn present_keys(&self) -> std::collections::HashSet<String> {
        self.lock()
            .values()
            .flat_map(|room| room.keys.values().cloned())
            .collect()
    }

    /// How many people are in each room; rooms that don't exist count 0.
    pub fn counts<'a>(&self, ids: &[&'a str]) -> Vec<(&'a str, usize)> {
        let rooms = self.lock();
        ids.iter()
            .map(|&id| (id, rooms.get(id).map_or(0, |room| room.peers.len())))
            .collect()
    }

    /// Delivers `data` from `from` to participant `to` of the same room.
    /// Unknown recipients are ignored. A full queue drops the message and
    /// reports `Relay::TargetFull` without kicking the recipient, so a flooder
    /// can't knock another participant out of the room.
    pub fn relay(&self, room_id: &str, from: u32, to: u32, data: Value) -> Relay {
        let target = self
            .lock()
            .get(room_id)
            .and_then(|room| room.peers.get(&to))
            .cloned();
        let Some(tx) = target else {
            return Relay::Missing;
        };
        let msg = json!({ "type": "signal", "from": from, "data": data }).to_string();
        match tx.try_send(msg) {
            Ok(()) => Relay::Delivered,
            Err(mpsc::error::TrySendError::Full(_)) => Relay::TargetFull,
            Err(mpsc::error::TrySendError::Closed(_)) => Relay::Missing,
        }
    }

    fn broadcast(&self, _room_id: &str, peers: &[(u32, Tx)], msg: &Value) {
        let msg = msg.to_string();
        for (_, tx) in peers {
            // A full or closed channel is skipped; unresponsive clients are
            // closed by their own WebSocket ping/pong timeout.
            let _ = tx.try_send(msg.clone());
        }
    }

    /// Removes a participant, tells the others and deletes the room once empty.
    pub fn leave(&self, room_id: &str, id: u32) {
        let now = Instant::now();
        let remaining: Vec<(u32, Tx)> = {
            let mut rooms = self.lock();
            let Some(room) = rooms.get_mut(room_id) else {
                return;
            };
            let was_present = room.peers.remove(&id).is_some();
            if !was_present {
                return;
            }
            let key = room.keys.remove(&id);
            room.sessions.remove(&id);
            room.nicks.remove(&id);
            room.ips.remove(&id);
            let owner_left = room.owner == Some(id);
            if owner_left {
                room.owner = None;
            }
            if let Some(key) = key {
                if !room.kicked.contains(&key) {
                    room.reconnect_until.retain(|_, until| *until > now);
                    room.reconnect_until.insert(key, now + RECONNECT_GRACE);
                }
            }
            let remaining = room
                .peers
                .iter()
                .map(|(&peer_id, peer_tx)| (peer_id, peer_tx.clone()))
                .collect();
            if room.peers.is_empty() {
                rooms.remove(room_id);
            }
            remaining
        };

        self.broadcast(
            room_id,
            &remaining,
            &json!({ "type": "peer-left", "id": id }),
        );
        if !remaining.is_empty() {
            self.broadcast(room_id, &remaining, &self.state(room_id));
        }
        println!(
            "[sala {}] participante {id} saiu ({}/{})",
            short(room_id),
            remaining.len(),
            self.max_peers
        );
        if remaining.is_empty() {
            println!("[sala {}] vazia, apagada", short(room_id));
        }
    }
}

/// Room IDs come from the URL: 1 to 64 characters of `[A-Za-z0-9_-]`.
pub fn valid_room_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Short prefix of the room ID for logs, so the full link never lands in them.
fn short(id: &str) -> &str {
    id.get(..6).unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer() -> (Tx, Rx) {
        queue()
    }

    fn next(rx: &mut Rx) -> Value {
        serde_json::from_str(&rx.try_recv().expect("expected a message")).unwrap()
    }

    #[test]
    fn join_numbers_participants_and_notifies_others() {
        let rooms = Rooms::default();
        let (tx1, mut rx1) = peer();
        let (tx2, mut rx2) = peer();

        assert_eq!(
            rooms.join("r", tx1),
            Join::Joined {
                id: 1,
                others: vec![]
            }
        );
        assert_eq!(
            rooms.join("r", tx2),
            Join::Joined {
                id: 2,
                others: vec![1]
            }
        );
        assert_eq!(next(&mut rx1), json!({ "type": "peer-joined", "id": 2 }));
        assert!(rx2.try_recv().is_err());
    }

    #[test]
    fn rooms_are_independent() {
        let rooms = Rooms::default();
        let (tx1, mut rx1) = peer();
        rooms.join("a", tx1);
        assert_eq!(
            rooms.join("b", peer().0),
            Join::Joined {
                id: 1,
                others: vec![]
            }
        );
        assert!(rx1.try_recv().is_err());
    }

    #[test]
    fn room_is_full_after_max_peers() {
        for max in [3, DEFAULT_MAX_PEERS] {
            let rooms = Rooms::new(max);
            assert_eq!(rooms.max_peers(), max);
            let receivers: Vec<_> = (0..max)
                .map(|_| {
                    let (tx, rx) = peer();
                    assert!(matches!(rooms.join("r", tx), Join::Joined { .. }));
                    rx
                })
                .collect();
            assert_eq!(rooms.join("r", peer().0), Join::Full);
            drop(receivers);
        }
    }

    #[test]
    fn default_allows_more_than_six() {
        assert_eq!(Rooms::default().max_peers(), DEFAULT_MAX_PEERS);
        const _: () = assert!(DEFAULT_MAX_PEERS > 6);
    }

    #[test]
    fn relay_reaches_only_the_target() {
        let rooms = Rooms::default();
        let (tx1, mut rx1) = peer();
        let (tx2, mut rx2) = peer();
        let (tx3, mut rx3) = peer();
        rooms.join("r", tx1);
        rooms.join("r", tx2);
        rooms.join("r", tx3);
        while rx1.try_recv().is_ok() {}
        while rx2.try_recv().is_ok() {}

        rooms.relay("r", 3, 1, json!({ "sharing": true }));
        rooms.relay("r", 3, 99, json!("ignored"));
        rooms.relay("other-room", 3, 2, json!("ignored"));

        assert_eq!(
            next(&mut rx1),
            json!({ "type": "signal", "from": 3, "data": { "sharing": true } })
        );
        assert!(rx2.try_recv().is_err());
        assert!(rx3.try_recv().is_err());
    }

    #[test]
    fn leave_notifies_others_and_deletes_empty_room() {
        let rooms = Rooms::default();
        let (tx1, mut rx1) = peer();
        rooms.join("r", tx1);
        rooms.join("r", peer().0);
        let _ = rx1.try_recv(); // peer-joined

        rooms.leave("r", 2);
        assert_eq!(next(&mut rx1), json!({ "type": "peer-left", "id": 2 }));

        rooms.leave("r", 1);
        // The room is gone, so numbering starts over.
        assert_eq!(
            rooms.join("r", peer().0),
            Join::Joined {
                id: 1,
                others: vec![]
            }
        );
    }

    #[test]
    fn no_new_rooms_past_the_limit() {
        let rooms = Rooms::with_max_rooms(4, 2);
        let (a, _ra) = peer();
        let (b, _rb) = peer();
        let (c, _rc) = peer();
        rooms.join("a", a);
        rooms.join("b", b);
        assert_eq!(rooms.join("c", peer().0), Join::ServerFull);
        // Existing rooms still take people.
        assert!(matches!(rooms.join("a", c), Join::Joined { .. }));
    }

    #[test]
    fn flooding_a_target_never_kicks_the_victim() {
        let rooms = Rooms::default();
        let (tx1, _stuck) = peer(); // never read
        let (tx2, mut rx2) = peer();
        rooms.join("r", tx1);
        rooms.join("r", tx2);
        // Peer 1 already has `peer-joined` in its queue, so the remaining
        // QUEUE - 1 messages fit and the next one reports TargetFull.
        let mut saw_full = false;
        for _ in 0..=QUEUE {
            if rooms.relay("r", 2, 1, json!("spam")) == Relay::TargetFull {
                saw_full = true;
            }
        }
        assert!(saw_full, "relay reports TargetFull once the queue fills");
        assert_eq!(
            rooms.counts(&["r"]),
            vec![("r", 2)],
            "the victim stays in the room instead of being kicked"
        );
        assert!(rx2.try_recv().is_err());
    }

    fn key(name: &str) -> Option<String> {
        Some(name.to_owned())
    }

    #[test]
    fn whoever_opens_the_room_owns_it() {
        let rooms = Rooms::default();
        let (a, _ra) = peer();
        let (b, _rb) = peer();
        rooms.join_as("r", a, key("dono"));
        rooms.join_as("r", b, key("outro"));
        assert_eq!(rooms.state("r")["owner"], 1);
        // Only the owner's commands count.
        assert!(!rooms.admin("r", 2, Admin::Lock(true)));
        assert!(rooms.admin("r", 1, Admin::Lock(true)));
        assert_eq!(rooms.state("r")["locked"], true);
    }

    #[test]
    fn owner_gets_the_room_back_after_reconnecting() {
        let rooms = Rooms::default();
        let (a, _ra) = peer();
        let (b, _rb) = peer();
        let (c, _rc) = peer();
        rooms.join_as("r", a, key("dono"));
        rooms.join_as("r", b, key("outro"));
        rooms.leave("r", 1);
        assert_eq!(rooms.state("r")["owner"], Value::Null);
        rooms.join_as("r", c, key("dono"));
        assert_eq!(rooms.state("r")["owner"], 3);
    }

    #[test]
    fn group_owner_owns_the_room_whoever_opens_it() {
        let rooms = Rooms::default();
        let (a, mut ra) = peer();
        let (b, _rb) = peer();
        let own = || "dono-do-grupo".to_owned();
        rooms.join_group("g", a, "membro".to_owned(), own(), Some("Rafa".to_owned()));
        assert_eq!(rooms.state("g")["owner"], Value::Null, "a member opened it");
        rooms.join_group("g", b, own(), own(), None);
        assert_eq!(rooms.state("g")["owner"], 2);
        // Who is in it, for the group's room list (#198).
        assert_eq!(
            rooms.occupants("g"),
            vec![
                (Some("membro".to_owned()), "Rafa".to_owned()),
                (Some(own()), String::new()),
            ]
        );
        assert!(rooms.occupants("nenhuma").is_empty());

        // Taken out of the group: out of the call too.
        rooms.remove_key("g", "membro");
        let mut got = Vec::new();
        while let Ok(msg) = ra.try_recv() {
            got.push(msg);
        }
        assert!(got.iter().any(|m| m.contains("kicked")));
        assert_eq!(rooms.counts(&["g"]), vec![("g", 1)]);

        assert_eq!(rooms.occupants("g"), vec![(Some(own()), String::new())]);

        rooms.close("g");
        assert_eq!(rooms.counts(&["g"]), vec![("g", 0)]);
    }

    #[test]
    fn locked_room_lets_only_the_owner_in() {
        let rooms = Rooms::default();
        let (a, _ra) = peer();
        rooms.join_as("r", a, key("dono"));
        rooms.admin("r", 1, Admin::Lock(true));
        assert_eq!(rooms.join_as("r", peer().0, key("outro")), Join::Locked);
        assert_eq!(rooms.join_as("r", peer().0, None), Join::Locked);
        assert!(
            matches!(
                rooms.join_as("r", peer().0, key("dono")),
                Join::Joined { .. }
            ),
            "owner on another tab"
        );
    }

    #[test]
    fn locked_room_lets_existing_member_reconnect_briefly() {
        let rooms = Rooms::default();
        let (a, _ra) = peer();
        let (b, _rb) = peer();
        rooms.join_as("r", a, key("dono"));
        rooms.join_as("r", b, key("amigo"));
        rooms.admin("r", 1, Admin::Lock(true));
        // Friend's socket drops and reconnects right away: allowed back in.
        rooms.leave("r", 2);
        assert!(matches!(
            rooms.join_as("r", peer().0, key("amigo")),
            Join::Joined { .. }
        ));
        // Strangers are still turned away.
        assert_eq!(rooms.join_as("r", peer().0, key("estranho")), Join::Locked);
    }

    #[test]
    fn kicked_participant_cannot_bypass_by_changing_key() {
        let rooms = Rooms::default();
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        let owner_ip: IpAddr = "203.0.113.1".parse().unwrap();
        let (a, _ra) = peer();
        let (b, _rb) = peer();
        rooms.join_as_from("r", a, key("dono"), None, owner_ip);
        rooms.join_as_from("r", b, key("chato"), None, ip);
        assert!(rooms.admin("r", 1, Admin::Kick(2)));
        // Changing ?dono= or dropping it from the same IP is still blocked.
        assert_eq!(
            rooms
                .join_as_from("r", peer().0, key("chave-nova"), None, ip)
                .0,
            Join::Kicked
        );
        assert_eq!(
            rooms.join_as_from("r", peer().0, None, None, ip).0,
            Join::Kicked
        );
        // The owner on the same IP (e.g. local tests or shared Wi-Fi) is never locked out.
        assert!(matches!(
            rooms.join_as_from("r", peer().0, key("dono"), None, ip).0,
            Join::Joined { .. }
        ));
    }

    #[test]
    fn kicked_out_and_kept_out() {
        let rooms = Rooms::default();
        let (a, mut ra) = peer();
        let (b, mut rb) = peer();
        rooms.join_as("r", a, key("dono"));
        rooms.join_as("r", b, key("chato"));
        while ra.try_recv().is_ok() {}
        assert!(!rooms.admin("r", 1, Admin::Kick(1)), "not yourself");
        assert!(rooms.admin("r", 1, Admin::Kick(2)));
        assert_eq!(next(&mut rb), json!({ "type": "kicked" }));
        assert_eq!(rooms.counts(&["r"]), vec![("r", 1)]);
        assert_eq!(rooms.join_as("r", peer().0, key("chato")), Join::Kicked);
        // The room forgets everything once empty.
        rooms.leave("r", 1);
        assert!(matches!(
            rooms.join_as("r", peer().0, key("chato")),
            Join::Joined { .. }
        ));
    }

    #[test]
    fn counts_people_per_room() {
        let rooms = Rooms::default();
        rooms.join("a", peer().0);
        rooms.join("a", peer().0);
        rooms.join("b", peer().0);
        assert_eq!(
            rooms.counts(&["a", "b", "nobody"]),
            vec![("a", 2), ("b", 1), ("nobody", 0)]
        );
    }

    #[test]
    fn room_id_validation() {
        assert!(valid_room_id("e45aa6c6740577e0"));
        assert!(valid_room_id("abc-DEF_123"));
        assert!(!valid_room_id(""));
        assert!(!valid_room_id("bad!id"));
        assert!(!valid_room_id("ção"));
        assert!(!valid_room_id(&"a".repeat(65)));
    }

    #[test]
    fn same_session_evicts_previous_room_and_frees_slot() {
        let rooms = Rooms::new(2);
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        let (a, mut ra) = peer();
        let (b, mut rb) = peer();
        let (a2, _ra2) = peer();
        let (c, _rc) = peer();

        assert!(matches!(
            rooms
                .join_as_from("block-1", a, key("u1"), key("u:1"), ip)
                .0,
            Join::Joined { id: 1, .. }
        ));
        assert!(matches!(
            rooms
                .join_as_from("block-1", b, key("u2"), key("u:2"), ip)
                .0,
            Join::Joined { id: 2, .. }
        ));
        while rb.try_recv().is_ok() {}

        // Same user jumps into block-2: immediately replaced in block-1.
        let (joined, evicted) = rooms.join_as_from("block-2", a2, key("u1"), key("u:1"), ip);
        assert!(matches!(joined, Join::Joined { id: 1, .. }));
        assert_eq!(evicted, vec![("block-1".to_owned(), 1)]);
        assert_eq!(next(&mut ra), json!({ "type": "peer-joined", "id": 2 }));
        assert_eq!(next(&mut ra), json!({ "type": "replaced" }));
        assert_eq!(next(&mut rb), json!({ "type": "peer-left", "id": 1 }));
        assert_eq!(
            rooms.counts(&["block-1", "block-2"]),
            vec![("block-1", 1), ("block-2", 1)]
        );

        // Jumping back to block-1 deletes now-empty block-2 immediately.
        let (a3, _ra3) = peer();
        let (joined, evicted) = rooms.join_as_from("block-1", a3, key("u1"), key("u:1"), ip);
        assert!(matches!(joined, Join::Joined { .. }));
        assert_eq!(evicted, vec![("block-2".to_owned(), 1)]);
        assert_eq!(
            rooms.counts(&["block-1", "block-2"]),
            vec![("block-1", 2), ("block-2", 0)]
        );

        // Room block-1 is now full (2/2): same user reconnecting replaces their own slot.
        let (a4, _ra4) = peer();
        let (joined, evicted) = rooms.join_as_from("block-1", a4, key("u1"), key("u:1"), ip);
        assert!(matches!(joined, Join::Joined { .. }));
        assert_eq!(evicted.len(), 1);
        assert_eq!(rooms.counts(&["block-1"]), vec![("block-1", 2)]);

        // A third distinct user still gets Join::Full.
        assert_eq!(
            rooms
                .join_as_from("block-1", c, key("u3"), key("u:3"), ip)
                .0,
            Join::Full
        );
    }

    #[test]
    fn rejected_join_does_not_evict_current_call() {
        let rooms = Rooms::default();
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        let (owner, _ro) = peer();
        let (u1, _ru1) = peer();
        rooms.join_as_from("locked", owner, key("dono"), key("u:owner"), ip);
        assert!(rooms.admin("locked", 1, Admin::Lock(true)));
        rooms.join_as_from("home", u1, key("u1"), key("u:1"), ip);

        let (joined, evicted) = rooms.join_as_from("locked", peer().0, key("u1"), key("u:1"), ip);
        assert_eq!(joined, Join::Locked);
        assert!(evicted.is_empty());
        assert_eq!(rooms.counts(&["home"]), vec![("home", 1)]);
    }

    #[test]
    fn short_never_panics() {
        assert_eq!(short("e45aa6c6740577e0"), "e45aa6");
        assert_eq!(short("abc"), "abc");
        assert_eq!(short("ççç"), "ççç");
    }
}
