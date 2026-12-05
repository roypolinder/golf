pub mod bot;
pub mod course;
pub mod map;
pub mod physics;
pub mod powerup;
pub mod rng;
pub mod room;

use crate::store::{self, RoomOwner};
use room::{Room, RoomMsg, Settings};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

const CODE_CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";

pub struct Hub {
    rooms: Mutex<HashMap<String, mpsc::UnboundedSender<RoomMsg>>>,
    pub instance: String,
    pub draining: AtomicBool,
}

impl Hub {
    pub fn new(instance: String) -> Arc<Self> {
        Arc::new(Self { rooms: Mutex::new(HashMap::new()), instance, draining: AtomicBool::new(false) })
    }

    pub fn room_count(&self) -> usize {
        self.rooms.lock().map(|r| r.len()).unwrap_or(0)
    }

    pub fn codes(&self) -> Vec<String> {
        self.rooms.lock().map(|r| r.keys().cloned().collect()).unwrap_or_default()
    }

    pub fn remove(&self, code: &str) {
        if let Ok(mut r) = self.rooms.lock() {
            r.remove(code);
        }
    }

    fn local(&self, code: &str) -> Option<mpsc::UnboundedSender<RoomMsg>> {
        self.rooms.lock().ok()?.get(code).filter(|tx| !tx.is_closed()).cloned()
    }

    fn spawn(self: &Arc<Self>, code: &str, build: impl FnOnce(&mut Room)) -> mpsc::UnboundedSender<RoomMsg> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut room = Room::new(code.to_string(), self.clone(), tx.clone(), Settings::default(), None);
        build(&mut room);
        if let Ok(mut r) = self.rooms.lock() {
            r.insert(code.to_string(), tx.clone());
        }
        tokio::spawn(room::run(room, rx));
        tx
    }

    pub fn random_code() -> String {
        let mut b = [0u8; 4];
        getrandom::fill(&mut b).expect("os randomness");
        b.iter().map(|x| CODE_CHARS[*x as usize % CODE_CHARS.len()] as char).collect()
    }

    /// A free code, reserved in the database for this instance.
    pub async fn reserve_code(&self) -> Result<String, String> {
        for _ in 0..30 {
            let code = Self::random_code();
            if self.local(&code).is_some() {
                continue;
            }
            let inst = self.instance.clone();
            let c = code.clone();
            let free = store::scope(async || {
                if store::tournament_by_code(&c).await?.is_some() {
                    return Ok(false);
                }
                match store::room_owner(&c, &inst).await? {
                    RoomOwner::Free => store::claim_room(&c, &inst).await,
                    _ => Ok(false),
                }
            })
            .await;
            match free {
                Ok(true) => return Ok(code),
                Ok(false) => continue,
                Err(err) => {
                    eprintln!("reserve code: {err}");
                    return Ok(code);
                }
            }
        }
        Err("Could not find a free room code, try again.".into())
    }

    pub async fn create_room(self: &Arc<Self>, settings: Settings) -> Result<(String, mpsc::UnboundedSender<RoomMsg>), String> {
        if self.draining.load(Ordering::Relaxed) {
            return Err("draining".into());
        }
        let code = self.reserve_code().await?;
        let tx = self.spawn(&code, |r| {
            *r = Room::new(code.clone(), r_hub(r), r_me(r), settings, None);
        });
        Ok((code, tx))
    }

    /// The room for a code: running here, restored from a snapshot, or (re)opened for a tournament.
    pub async fn find_room(self: &Arc<Self>, code: &str) -> Result<mpsc::UnboundedSender<RoomMsg>, String> {
        let code = code.trim().to_uppercase();
        if code.len() != 4 || !code.bytes().all(|c| CODE_CHARS.contains(&c)) {
            return Err("That's not a room code.".into());
        }
        if let Some(tx) = self.local(&code) {
            return Ok(tx);
        }
        let inst = self.instance.clone();
        let c = code.clone();
        let found = store::scope(async || -> Result<(RoomOwner, Option<serde_json::Value>), String> {
            let owner = store::room_owner(&c, &inst).await?;
            let tournament = store::tournament_by_code(&c).await?;
            Ok((owner, tournament))
        })
        .await;
        let (owner, tournament) = match found {
            Ok(v) => v,
            Err(err) => {
                eprintln!("find room {code}: {err}");
                return Err("Room not found.".into());
            }
        };
        if let Some(tx) = self.local(&code) {
            return Ok(tx);
        }
        match owner {
            RoomOwner::Elsewhere => Err("elsewhere".into()),
            RoomOwner::Restore(snap) => {
                if !self.claim(&code).await {
                    return Err("elsewhere".into());
                }
                Ok(self.spawn(&code, |r| r.restore(&snap, tournament.clone())))
            }
            RoomOwner::Free => match tournament {
                Some(t) => {
                    if !self.claim(&code).await {
                        return Err("elsewhere".into());
                    }
                    let settings: Settings = serde_json::from_value(t["settings"].clone()).unwrap_or_default();
                    Ok(self.spawn(&code, |r| {
                        *r = Room::new(code.clone(), r_hub(r), r_me(r), settings, Some(t.clone()));
                    }))
                }
                None => Err("Room not found. Check the code?".into()),
            },
        }
    }

    async fn claim(&self, code: &str) -> bool {
        let (c, inst) = (code.to_string(), self.instance.clone());
        store::scope(async || store::claim_room(&c, &inst).await).await.unwrap_or(true)
    }

    pub fn drain(&self) {
        self.draining.store(true, Ordering::Relaxed);
        if let Ok(r) = self.rooms.lock() {
            for tx in r.values() {
                let _ = tx.send(RoomMsg::Drain);
            }
        }
    }

    /// Save every room and tell its players to reconnect (to the next instance).
    pub async fn shutdown(&self) {
        let txs: Vec<_> = self.rooms.lock().map(|r| r.values().cloned().collect()).unwrap_or_default();
        let mut waits = vec![];
        for tx in txs {
            let (done, wait) = oneshot::channel();
            if tx.send(RoomMsg::Shutdown(done)).is_ok() {
                waits.push(wait);
            }
        }
        for w in waits {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), w).await;
        }
        // give the release writes a moment
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    }
}

// Helpers so a freshly spawned room can be rebuilt with different settings.
fn r_hub(r: &Room) -> Arc<Hub> {
    r.hub_handle()
}
fn r_me(r: &Room) -> mpsc::UnboundedSender<RoomMsg> {
    r.me_handle()
}
