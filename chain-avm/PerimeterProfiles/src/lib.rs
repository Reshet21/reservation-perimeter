#![no_std]
#![forbid(unsafe_code)]

//! PerimeterProfiles вЂ” RESERVATION: PERIMETER on-chain profile registry,
//! ported from TVM-Solidity `PerimeterProfiles.sol` to **Acki Nacki AVM (Rust -> Core-WASM V2)**.
//!
//! Original semantics preserved:
//!  - profile keyed by player; first create -> rating 1000;
//!  - rating is computed BY THE CONTRACT, never accepted from client:
//!    win +25 / loss -15 (floor 0); battles++; totalBattles++;
//!  - anti-replay: battleHash != 0 && battleHash != lastBattleHash;
//!  - bindWallet: 8..=256 byte wallet addr; only profile owner;
//!  - saveGame: cloud save blob <= 32768 bytes; bound to key.
//!
//! ---- AVM model mapping (differs from TVM!) ----
//! TVM `msg.pubkey()` per message      -> player key = `Caller::Internal(account_id)`
//!                                        or `Caller::External(key)`.
//! TVM `tvm.accept()`                  -> not needed on AVM.
//! TVM `require(pubkey!=0,100)`        -> owner key written in `init`, slot 0.
//! TVM `gosh.cnvrtshellq` / `topUp`    -> REMOVED: no such call on AVM; SHELL is
//!                                        funded by internal message / shellnet.mint.
//! TVM `mapping` + `uint256[]`         -> manual byte-serialized records.
//! TVM `constructor(value)`            -> `init`.
//! TVM free `getX` view methods        -> `StateUpdate::FullReplace(unchanged)` +
//!                                        `callback_result_body`; state also readable
//!                                        off-chain via `avm-local-stand inspect`.
//!
//! ---- state layout (little-endian) ----
//! [0..32]  owner ed25519 key (AVM owner_key_offset = 0; preserved across full replace)
//! [32..36] total_players u32
//! [36..40] total_battles u32
//! then records, each:
//!   key[32] rating u32 wins u32 losses u32 battles u32 last_battle_hash u64
//!   updated_at u32 save_updated_at u32 exists u8
//!   nick_len u32 nick[] wallet_len u32 wallet[] save_len u32 save[]
//!
//! ---- method args (raw canonical bytes, NOT json) ----
//! perimeter.createProfile : nick bytes
//! perimeter.bindWallet    : wallet bytes (len 8..=256)
//! perimeter.saveGame      : blob bytes (len <= 32768)
//! perimeter.reportBattle  : win u8 (0|1) + battleHash u64 LE   (9 bytes)
//! perimeter.getProfile    : key 32
//! perimeter.getPlayers    : offset u32 LE + limit u32 LE        (8 bytes)
//! perimeter.getSave       : key 32
//! perimeter.getStats      : (no args)
//!
//! ---- callback_result_body for getters (little-endian) ----
//! getProfile : rating u32 wins u32 losses u32 battles u32 last_battle_hash u64
//!              updated_at u32 exists u8 nick_len u32 nick[] wallet_len u32 wallet[]
//! getPlayers : count u32 (key32)*
//! getSave    : save_updated_at u32 save_len u32 save[]
//! getStats   : total_players u32 total_battles u32

extern crate alloc;

use alloc::vec::Vec;
use alloc::vec;

use avm_contract_sdk::{
    set_owner_key, Caller, Contract, MessageInput, MessageOutput, StateUpdate, OWNER_KEY_BYTES,
};

const OWNER_KEY_OFFSET: u32 = 0;
const HEADER_BYTES: usize = OWNER_KEY_BYTES + 4 + 4;
const RATING_START: u32 = 1000;
const RATING_WIN: u32 = 25;
const RATING_LOSS: u32 = 15;
const WALLET_MIN: usize = 8;
const WALLET_MAX: usize = 256;
const SAVE_MAX: usize = 32768;

// ---- status codes (mirror Solidity + avm-contract.toml) ----
const E_CONSTRUCTOR_PUBKEY_ZERO: u32 = 1100;
const E_NOT_SIGNED: u32 = 1101;
const E_PROFILE_NOT_FOUND: u32 = 1102;
const E_BATTLE_HASH_ZERO: u32 = 1103;
const E_BATTLE_REPLAY: u32 = 1104;
const E_WALLET_LEN: u32 = 1105;
const E_SAVE_TOO_LONG: u32 = 1106;
const E_INVALID_ARGS: u32 = 1107;
const E_INVALID_STATE: u32 = 1108;
const E_UNKNOWN_METHOD: u32 = 1109;

// ---- method ids = blake3(name)[:8] LE; verified against generated contract.acab ----
const M_CREATE_PROFILE: u64 = 0xe300b7862214dc23;
const M_BIND_WALLET: u64 = 0xbdea6601a6eaeca6;
const M_SAVE_GAME: u64 = 0xe8d4fc9c01a524fc;
const M_REPORT_BATTLE: u64 = 0x270722fd32ef6ddf;
const M_GET_PROFILE: u64 = 0x1f83e6bc9336ce7a;
const M_GET_PLAYERS: u64 = 0x300957bd72e2f1b8;
const M_GET_SAVE: u64 = 0xd5eaa08b38f438a8;
const M_GET_STATS: u64 = 0xd643f0168f71f4c3;

pub struct PerimeterProfiles;

#[derive(Clone)]
struct Profile {
    key: [u8; OWNER_KEY_BYTES],
    rating: u32,
    wins: u32,
    losses: u32,
    battles: u32,
    last_battle_hash: u64,
    updated_at: u32,
    save_updated_at: u32,
    exists: bool,
    nick: Vec<u8>,
    wallet_addr: Vec<u8>,
    save_blob: Vec<u8>,
}

impl Profile {
    fn empty(key: [u8; OWNER_KEY_BYTES]) -> Self {
        Self {
            key,
            rating: 0,
            wins: 0,
            losses: 0,
            battles: 0,
            last_battle_hash: 0,
            updated_at: 0,
            save_updated_at: 0,
            exists: false,
            nick: Vec::new(),
            wallet_addr: Vec::new(),
            save_blob: Vec::new(),
        }
    }
}

impl Contract for PerimeterProfiles {
    fn init(input: MessageInput<'_>) -> MessageOutput {
        // owner slot 0; totals 0; no profiles. constructor pubkey != 0 (Solidity require 100).
        let mut data = vec![0u8; HEADER_BYTES];
        if let Ok(deploy) = input.deploy() {
            let owner = deploy.owner_id();
            if owner == [0u8; OWNER_KEY_BYTES] {
                return MessageOutput::failure(E_CONSTRUCTOR_PUBKEY_ZERO);
            }
            // slot is inside data; ignore EncodeError (cannot fail, slot fits).
            let _ = set_owner_key(&mut data, OWNER_KEY_OFFSET, owner);
        }
        MessageOutput::success(StateUpdate::FullReplace(data))
    }

    fn process_message(input: MessageInput<'_>) -> MessageOutput {
        // onlySigned: caller required (AVM admission already enforces owner for external).
        let key = match caller_key(input.caller) {
            Some(k) => k,
            None => return MessageOutput::failure(E_NOT_SIGNED),
        };

        let state = input.state;
        if state.len() < HEADER_BYTES {
            return MessageOutput::failure(E_INVALID_STATE);
        }
        let mut owner = [0u8; OWNER_KEY_BYTES];
        owner.copy_from_slice(&state[0..OWNER_KEY_BYTES]);

        let (mut profiles, mut total_players, mut total_battles) = match load(state) {
            Some(v) => v,
            None => return MessageOutput::failure(E_INVALID_STATE),
        };

        let method = input.message.method_id();
        let body = input.message.body();
        let now = input.context.block_time;

        match method {
            M_CREATE_PROFILE => {
                let nick = abi_bytes(body).to_vec();
                match profiles.iter().position(|p| p.key == key) {
                    Some(i) => {
                        profiles[i].nick = nick;
                        profiles[i].updated_at = now;
                    }
                    None => {
                        let mut p = Profile::empty(key);
                        p.exists = true;
                        p.rating = RATING_START;
                        p.nick = nick;
                        p.updated_at = now;
                        profiles.push(p);
                        total_players = total_players.saturating_add(1);
                    }
                }
                ok_state(owner, total_players, total_battles, &profiles)
            }

            M_BIND_WALLET => {
                let idx = match profiles.iter().position(|p| p.key == key && p.exists) {
                    Some(i) => i,
                    None => return MessageOutput::failure(E_PROFILE_NOT_FOUND),
                };
                let wallet = abi_bytes(body);
                let len = wallet.len();
                if len < WALLET_MIN || len > WALLET_MAX {
                    return MessageOutput::failure(E_WALLET_LEN);
                }
                profiles[idx].wallet_addr = wallet.to_vec();
                profiles[idx].updated_at = now;
                ok_state(owner, total_players, total_battles, &profiles)
            }

            M_SAVE_GAME => {
                let idx = match profiles.iter().position(|p| p.key == key && p.exists) {
                    Some(i) => i,
                    None => return MessageOutput::failure(E_PROFILE_NOT_FOUND),
                };
                let blob = abi_bytes(body);
                if blob.len() > SAVE_MAX {
                    return MessageOutput::failure(E_SAVE_TOO_LONG);
                }
                profiles[idx].save_blob = blob.to_vec();
                profiles[idx].save_updated_at = now;
                profiles[idx].updated_at = now;
                ok_state(owner, total_players, total_battles, &profiles)
            }

            M_REPORT_BATTLE => {
                let idx = match profiles.iter().position(|p| p.key == key && p.exists) {
                    Some(i) => i,
                    None => return MessageOutput::failure(E_PROFILE_NOT_FOUND),
                };
                // win u8 + battleHash u64 LE (possibly after u32 len prefix)
                let args = abi_bytes(body);
                if args.len() < 9 {
                    return MessageOutput::failure(E_INVALID_ARGS);
                }
                let win = args[0] != 0;
                let mut hb = [0u8; 8];
                hb.copy_from_slice(&args[1..9]);
                let battle_hash = u64::from_le_bytes(hb);
                if battle_hash == 0 {
                    return MessageOutput::failure(E_BATTLE_HASH_ZERO);
                }
                if battle_hash == profiles[idx].last_battle_hash {
                    return MessageOutput::failure(E_BATTLE_REPLAY);
                }
                if win {
                    profiles[idx].wins = profiles[idx].wins.saturating_add(1);
                    profiles[idx].rating = profiles[idx].rating.saturating_add(RATING_WIN);
                } else {
                    profiles[idx].losses = profiles[idx].losses.saturating_add(1);
                    profiles[idx].rating = profiles[idx].rating.saturating_sub(RATING_LOSS);
                }
                profiles[idx].battles = profiles[idx].battles.saturating_add(1);
                profiles[idx].last_battle_hash = battle_hash;
                profiles[idx].updated_at = now;
                total_battles = total_battles.saturating_add(1);
                ok_state(owner, total_players, total_battles, &profiles)
            }

            M_GET_PROFILE => {
                let mut key2 = [0u8; OWNER_KEY_BYTES];
                if body.len() < OWNER_KEY_BYTES {
                    return MessageOutput::failure(E_INVALID_ARGS);
                }
                key2.copy_from_slice(&body[0..OWNER_KEY_BYTES]);
                let out_state = current_state(state);
                let mut out = MessageOutput::success(StateUpdate::FullReplace(out_state));
                if input.message.has_callback_request() {
                    out.callback_result_body = match profiles.iter().find(|p| p.key == key2 && p.exists) {
                        Some(p) => profile_cb(p),
                        None => profile_cb(&Profile::empty(key2)),
                    };
                }
                out
            }

            M_GET_PLAYERS => {
                let pargs = abi_bytes(body);
                if pargs.len() < 8 {
                    return MessageOutput::failure(E_INVALID_ARGS);
                }
                let offset = u32::from_le_bytes(pargs[0..4].try_into().unwrap_or([0; 4])) as usize;
                let limit = u32::from_le_bytes(pargs[4..8].try_into().unwrap_or([0; 4])) as usize;
                let mut keys: Vec<[u8; OWNER_KEY_BYTES]> =
                    profiles.iter().filter(|p| p.exists).map(|p| p.key).collect();
                keys.sort();
                let total = keys.len();
                let mut cb = Vec::new();
                if offset >= total || limit == 0 {
                    put_u32(&mut cb, 0);
                } else {
                    let end = total.min(offset.saturating_add(limit));
                    let slice = &keys[offset..end];
                    put_u32(&mut cb, slice.len() as u32);
                    for k in slice {
                        cb.extend_from_slice(k);
                    }
                }
                let out_state = current_state(state);
                let mut out = MessageOutput::success(StateUpdate::FullReplace(out_state));
                if input.message.has_callback_request() { out.callback_result_body = cb; }
                out
            }

            M_GET_SAVE => {
                let mut key2 = [0u8; OWNER_KEY_BYTES];
                if body.len() < OWNER_KEY_BYTES {
                    return MessageOutput::failure(E_INVALID_ARGS);
                }
                key2.copy_from_slice(&body[0..OWNER_KEY_BYTES]);
                let mut cb = Vec::new();
                match profiles.iter().find(|p| p.key == key2 && p.exists) {
                    Some(p) => {
                        put_u32(&mut cb, p.save_updated_at);
                        put_bytes(&mut cb, &p.save_blob);
                    }
                    None => {
                        put_u32(&mut cb, 0);
                        put_u32(&mut cb, 0);
                    }
                }
                let out_state = current_state(state);
                let mut out = MessageOutput::success(StateUpdate::FullReplace(out_state));
                if input.message.has_callback_request() { out.callback_result_body = cb; }
                out
            }

            M_GET_STATS => {
                let mut cb = Vec::new();
                put_u32(&mut cb, total_players);
                put_u32(&mut cb, total_battles);
                let out_state = current_state(state);
                let mut out = MessageOutput::success(StateUpdate::FullReplace(out_state));
                if input.message.has_callback_request() { out.callback_result_body = cb; }
                out
            }

            _ => MessageOutput::failure(E_UNKNOWN_METHOD),
        }
    }
}

// ---------- helpers ----------

/// AVM `kind="bytes"` args carry a u32 little-endian length prefix; `fixed_bytes` do not.
/// Robustly strip the prefix when it exactly matches the remaining length; else return raw.
fn abi_bytes(body: &[u8]) -> &[u8] {
    if body.len() >= 4 {
        if let Ok(len4) = body[0..4].try_into() {
            let len = u32::from_le_bytes(len4) as usize;
            if len == body.len() - 4 {
                return &body[4..];
            }
        }
    }
    body
}

fn caller_key(c: Caller) -> Option<[u8; OWNER_KEY_BYTES]> {
    match c {
        Caller::Internal(addr) => Some(addr.account_id),
        Caller::External(k) => Some(k),
    }
}

fn ok_state(
    owner: [u8; OWNER_KEY_BYTES],
    total_players: u32,
    total_battles: u32,
    profiles: &[Profile],
) -> MessageOutput {
    MessageOutput::success(StateUpdate::FullReplace(store(owner, total_players, total_battles, profiles)))
}

fn current_state(state: &[u8]) -> Vec<u8> {
    state.to_vec()
}

fn profile_cb(p: &Profile) -> Vec<u8> {
    let mut cb = Vec::new();
    put_u32(&mut cb, p.rating);
    put_u32(&mut cb, p.wins);
    put_u32(&mut cb, p.losses);
    put_u32(&mut cb, p.battles);
    put_u64(&mut cb, p.last_battle_hash);
    put_u32(&mut cb, p.updated_at);
    cb.push(p.exists as u8);
    put_bytes(&mut cb, &p.nick);
    put_bytes(&mut cb, &p.wallet_addr);
    cb
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_u32(out, b.len() as u32);
    out.extend_from_slice(b);
}

fn store(owner: [u8; OWNER_KEY_BYTES], total_players: u32, total_battles: u32, profiles: &[Profile]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_BYTES + profiles.len() * 96);
    out.extend_from_slice(&owner);
    put_u32(&mut out, total_players);
    put_u32(&mut out, total_battles);
    for p in profiles {
        out.extend_from_slice(&p.key);
        put_u32(&mut out, p.rating);
        put_u32(&mut out, p.wins);
        put_u32(&mut out, p.losses);
        put_u32(&mut out, p.battles);
        put_u64(&mut out, p.last_battle_hash);
        put_u32(&mut out, p.updated_at);
        put_u32(&mut out, p.save_updated_at);
        out.push(p.exists as u8);
        put_bytes(&mut out, &p.nick);
        put_bytes(&mut out, &p.wallet_addr);
        put_bytes(&mut out, &p.save_blob);
    }
    out
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let s = self.b.get(self.pos..end)?;
        self.pos = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        let s = self.take(1)?;
        Some(s[0])
    }
    fn u32(&mut self) -> Option<u32> {
        let s = self.take(4)?;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        let s = self.take(8)?;
        Some(u64::from_le_bytes(s.try_into().ok()?))
    }
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
    }
}

fn load(state: &[u8]) -> Option<(Vec<Profile>, u32, u32)> {
    if state.len() < HEADER_BYTES {
        return None;
    }
    let total_players = u32::from_le_bytes(state[32..36].try_into().ok()?);
    let total_battles = u32::from_le_bytes(state[36..40].try_into().ok()?);
    let mut r = Reader::new(&state[HEADER_BYTES..]);
    let mut profiles = Vec::new();
    while r.pos < r.b.len() {
        let key_slice = r.take(OWNER_KEY_BYTES)?;
        let mut key = [0u8; OWNER_KEY_BYTES];
        key.copy_from_slice(key_slice);
        let rating = r.u32()?;
        let wins = r.u32()?;
        let losses = r.u32()?;
        let battles = r.u32()?;
        let last_battle_hash = r.u64()?;
        let updated_at = r.u32()?;
        let save_updated_at = r.u32()?;
        let exists = r.u8()? != 0;
        let nick = r.bytes()?.to_vec();
        let wallet_addr = r.bytes()?.to_vec();
        let save_blob = r.bytes()?.to_vec();
        profiles.push(Profile {
            key,
            rating,
            wins,
            losses,
            battles,
            last_battle_hash,
            updated_at,
            save_updated_at,
            exists,
            nick,
            wallet_addr,
            save_blob,
        });
    }
    // totals recomputed defensively; keep stored values if sane.
    let _ = total_players;
    let players = profiles.iter().filter(|p| p.exists).count() as u32;
    Some((profiles, players, total_battles))
}

avm_contract_sdk::export_message_contract!(PerimeterProfiles);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_bytes_strips_u32_prefix() {
        let raw = b"hello";
        let mut pref = 5u32.to_le_bytes().to_vec();
        pref.extend_from_slice(raw);
        assert_eq!(abi_bytes(&pref), raw);
        assert_eq!(abi_bytes(raw), raw);
    }

    #[test]
    fn store_load_roundtrip() {
        let owner = [7u8; OWNER_KEY_BYTES];
        let mut p = Profile::empty([9u8; OWNER_KEY_BYTES]);
        p.exists = true;
        p.rating = 1000;
        p.wins = 3;
        p.losses = 1;
        p.battles = 4;
        p.last_battle_hash = 0xdead_beef;
        p.updated_at = 123;
        p.save_updated_at = 124;
        p.nick = b"Hmury".to_vec();
        p.wallet_addr = b"0xabc".to_vec();
        p.save_blob = b"{}".to_vec();
        let profiles = alloc::vec![p.clone()];
        let bytes = store(owner, 1, 4, &profiles);
        let (loaded, total_players, total_battles) = load(&bytes).expect("load");
        assert_eq!(total_players, 1);
        assert_eq!(total_battles, 4);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].key, p.key);
        assert_eq!(loaded[0].rating, 1000);
        assert_eq!(loaded[0].wins, 3);
        assert_eq!(loaded[0].last_battle_hash, 0xdead_beef);
        assert_eq!(loaded[0].nick, b"Hmury");
        assert_eq!(loaded[0].save_blob, b"{}".to_vec());
        assert!(loaded[0].exists);
        assert_eq!(&bytes[0..OWNER_KEY_BYTES], &owner[..]);
    }
}
