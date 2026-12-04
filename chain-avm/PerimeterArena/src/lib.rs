#![no_std]
#![forbid(unsafe_code)]

//! PerimeterArena — RESERVATION: PERIMETER PvP rooms on Acki Nacki AVM, **PURE NATIVE SHELL**.
//! No in-game `credits`, no conversions, no vmSHELL, no `gosh.cnvrtshellq`.
//!
//! SHELL = ordinary transferable value `currency_id = 2` (`CurrencyAmount`, `u128`).
//! `fuel_fee_shells` (gas) is SEPARATE from transferred value. **External messages carry no value**;
//! players pay stakes from their own wallet via an INTERNAL message carrying `extra[currency_id=2]`
//! (e.g. `wallet.send`); `caller = Caller::Internal(player)`. 
//!
//! Accumulator note: nothing in this contract feeds Acki Nacki's protocol-level Accumulator
//! directly; SHELL spent on gas/fees + stables backing SHELL go there at protocol level. The game
//! itself only uses SHELL `currency_id=2`. `mintCredits`/`depositFor` are REMOVED (cannot mint SHELL).
//!
//! Model (1x1/2x2/4x4, stake in SHELL, `ROOM_TIMEOUT=3600`):
//!  createRoom(mode,stake,naked) + SHELL value >= stake -> escrow; joinRoom + SHELL >= stake -> escrow;
//!  commitResult(roomId,winner,battleHash) TWO matching signatures (same winner + same hash, host/guest,
//!    hostClaim!=0) -> bank stake*2 -> winner (OutboundIntent SHELL); state=3;
//!  cancelRoom (host, empty) -> refund host; timeoutRoom (ts>deadline) -> refund both;
//!  no per-player `balance`; contract holds escrowed SHELL; `MODE_1X1/2X2/4X4`; `nextRoomId=1`; `openRooms`.
//! status codes >=1000. args raw `kind=bytes` (0x); NOT json. method_id=blake3(name)[:8] LE.
//!  createRoom args: mode u8 + stake u128 LE + naked u8  (+ SHELL `extra[2]` >= stake)
//!  joinRoom/cancelRoom/timeoutRoom: roomId u64  (+ SHELL `extra[2]` >= stake for joinRoom)
//!  commitResult: roomId u64 + winner address(dapp32+account32) + battleHash u64
//!  getRoom: roomId u64; getBalance removed; getArenaStats none.

extern crate alloc;

use alloc::vec::Vec;
use alloc::vec;

use avm_contract_sdk::{
    set_owner_key, AccountAddress, Caller, Contract, CurrencyAmount, MessageInput, MessageOutput,
    OutboundIntent, StateUpdate, OWNER_KEY_BYTES,
};

const OWNER_KEY_OFFSET: u32 = 0;
const SHELL_CURRENCY_ID: u32 = 2; // Acki Nacki SHELL (ordinary value); FUEL is separate gas, NACKL=1
const KEY_LEN: usize = OWNER_KEY_BYTES;
const ADDR_BYTES: usize = KEY_LEN + KEY_LEN; // dapp_id + account_id
const HEADER_BYTES: usize = OWNER_KEY_BYTES + 8 + 4;
const RECEIVE_METHOD_ID: u64 = 0x545c_8dab_459b_5349; // wallet.receive
const OUTBOUND_FUEL: u128 = 1; // fuel reserve for outbound SHELL (unused refunded/burned)

const MODE_1X1: u8 = 1;
const MODE_2X2: u8 = 2;
const MODE_4X4: u8 = 4;
const ROOM_TIMEOUT: u64 = 3600;

const E_NOT_OWNER: u32 = 1100;
const E_NOT_SIGNED: u32 = 1101;
const E_CONSTRUCTOR_PUBKEY_ZERO: u32 = 1102;
const E_INSUFFICIENT_SHELL: u32 = 1200; // not enough SHELL `extra[2]` for stake
const E_INVALID_MODE: u32 = 1201;
const E_ROOM_NOT_OPEN: u32 = 1202;
const E_ROOM_NOT_IN_BATTLE: u32 = 1203;
const E_IS_HOST: u32 = 1204;
const E_NOT_HOST: u32 = 1205;
const E_NOT_PARTICIPANT: u32 = 1206;
const E_INVALID_WINNER: u32 = 1207;
const E_TIMEOUT_NOT_REACHED: u32 = 1208;
const E_INVALID_ARGS: u32 = 1209;
const E_INVALID_STATE: u32 = 1210;
const E_UNKNOWN_METHOD: u32 = 1211;
const E_INVALID_ROOM: u32 = 1212;

// pure SHELL: `depositFor`/`withdraw` credits REMOVED; only room methods + reads.
const M_CREATE_ROOM: u64 = 0x3b4ea2a02efac70b;
const M_JOIN_ROOM: u64 = 0x30bd70ffdaefba29;
const M_CANCEL_ROOM: u64 = 0x3cd25c8d074c3c65;
const M_TIMEOUT_ROOM: u64 = 0xe8e7d469a5572a1f;
const M_COMMIT_RESULT: u64 = 0xdcab628c299cdf88;
const M_GET_ROOM: u64 = 0x52f1797b4ef97f81;
const M_GET_ARENA_STATS: u64 = 0xd5dd89d16f7ed0f9;

pub struct PerimeterArena;

#[derive(Clone)]
struct Room {
    id: u64,
    host: AccountAddress,
    guest: AccountAddress,
    mode: u8,
    stake: u128,
    naked: bool,
    state: u8,
    deadline: u64,
    host_claim_winner: AccountAddress,
    guest_claim_winner: AccountAddress,
    host_hash: u64,
    guest_hash: u64,
    host_claimed: bool,
    guest_claimed: bool,
}

const ZERO_ADDR: AccountAddress = AccountAddress { dapp_id: [0; 32], account_id: [0; 32] };

impl Contract for PerimeterArena {
    fn init(input: MessageInput<'_>) -> MessageOutput {
        let mut data = vec![0u8; HEADER_BYTES];
        if let Ok(deploy) = input.deploy() {
            let owner = deploy.owner_id();
            if owner == [0u8; OWNER_KEY_BYTES] { return MessageOutput::failure(E_CONSTRUCTOR_PUBKEY_ZERO); }
            let _ = set_owner_key(&mut data, OWNER_KEY_OFFSET, owner);
        }
        data[OWNER_KEY_BYTES..OWNER_KEY_BYTES + 8].copy_from_slice(&1u64.to_le_bytes());
        MessageOutput::success(StateUpdate::FullReplace(data))
    }

    fn process_message(input: MessageInput<'_>) -> MessageOutput {
        // caller always present; `caller_key` not blocked. external cannot carry stake (paid_shell=0).
        let caller = caller_address(input.caller);
        let state = input.state;
        if state.len() < HEADER_BYTES { return MessageOutput::failure(E_INVALID_STATE); }
        let mut owner = [0u8; OWNER_KEY_BYTES]; owner.copy_from_slice(&state[0..OWNER_KEY_BYTES]);
        let mut st = match State::load(state) { Some(s) => s, None => return MessageOutput::failure(E_INVALID_STATE) };

        let method = input.message.method_id();
        let body = abi_bytes(input.message.body());
        let now = input.context.block_time as u64;
        let paid_shell = received_shell(&input); // SHELL `extra[2]` attached to THIS message

        match method {
            M_CREATE_ROOM => {
                let mode = match body.first() { Some(m) => *m, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let stake = match take_u128(body, 1) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let naked = body.get(17).map(|b| *b != 0).unwrap_or(false);
                if !(mode == MODE_1X1 || mode == MODE_2X2 || mode == MODE_4X4) { return MessageOutput::failure(E_INVALID_MODE); }
                if paid_shell < stake { return MessageOutput::failure(E_INSUFFICIENT_SHELL); } // stake SHELL escrowed
                let id = st.next_room_id; st.next_room_id = st.next_room_id.saturating_add(1);
                st.rooms.push(Room { id, host: caller, guest: ZERO_ADDR, mode, stake, naked, state: 1, deadline: 0, host_claim_winner: ZERO_ADDR, guest_claim_winner: ZERO_ADDR, host_hash: 0, guest_hash: 0, host_claimed: false, guest_claimed: false });
                st.open_rooms = st.open_rooms.saturating_add(1);
                let mut out = ok(&st, owner);
                if input.message.has_callback_request() { out.callback_result_body = id.to_le_bytes().to_vec(); }
                out
            }
            M_JOIN_ROOM => {
                let room_id = match take_u64(body, 0) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let idx = match st.rooms.iter().position(|r| r.id == room_id) { Some(i) => i, None => return MessageOutput::failure(E_INVALID_ROOM) };
                if st.rooms[idx].state != 1 { return MessageOutput::failure(E_ROOM_NOT_OPEN); }
                if caller == st.rooms[idx].host { return MessageOutput::failure(E_IS_HOST); }
                if paid_shell < st.rooms[idx].stake { return MessageOutput::failure(E_INSUFFICIENT_SHELL); } // guest escrow
                st.rooms[idx].guest = caller; st.rooms[idx].state = 2; st.rooms[idx].deadline = now.saturating_add(ROOM_TIMEOUT);
                st.open_rooms = st.open_rooms.saturating_sub(1);
                ok(&st, owner)
            }
            M_CANCEL_ROOM => {
                let room_id = match take_u64(body, 0) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let idx = match st.rooms.iter().position(|r| r.id == room_id) { Some(i) => i, None => return MessageOutput::failure(E_INVALID_ROOM) };
                if st.rooms[idx].state != 1 { return MessageOutput::failure(E_ROOM_NOT_OPEN); }
                if st.rooms[idx].host != caller { return MessageOutput::failure(E_NOT_HOST); }
                let host = st.rooms[idx].host; let stake = st.rooms[idx].stake;
                st.rooms[idx].state = 3; st.open_rooms = st.open_rooms.saturating_sub(1);
                ok_with(ok(&st, owner), pay(host, stake)) // refund host SHELL
            }
            M_TIMEOUT_ROOM => {
                let room_id = match take_u64(body, 0) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let idx = match st.rooms.iter().position(|r| r.id == room_id) { Some(i) => i, None => return MessageOutput::failure(E_INVALID_ROOM) };
                if st.rooms[idx].state != 2 { return MessageOutput::failure(E_ROOM_NOT_IN_BATTLE); }
                if now <= st.rooms[idx].deadline { return MessageOutput::failure(E_TIMEOUT_NOT_REACHED); }
                let host = st.rooms[idx].host; let guest = st.rooms[idx].guest; let stake = st.rooms[idx].stake;
                st.rooms[idx].state = 3;
                let mut out = ok(&st, owner); out.outbound_intents = alloc::vec![pay(host, stake), pay(guest, stake)]; out
            }
            M_COMMIT_RESULT => {
                let room_id = match take_u64(body, 0) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let winner = match take_addr(body, 8) { Some(a) => a, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let battle_hash = match take_u64_at(body, 8 + ADDR_BYTES) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let idx = match st.rooms.iter().position(|r| r.id == room_id) { Some(i) => i, None => return MessageOutput::failure(E_INVALID_ROOM) };
                if st.rooms[idx].state != 2 { return MessageOutput::failure(E_ROOM_NOT_IN_BATTLE); }
                let host = st.rooms[idx].host; let guest = st.rooms[idx].guest;
                if !(caller == host || caller == guest) { return MessageOutput::failure(E_NOT_PARTICIPANT); }
                if !(winner == host || winner == guest) { return MessageOutput::failure(E_INVALID_WINNER); }
                if caller == host { st.rooms[idx].host_claim_winner = winner; st.rooms[idx].host_hash = battle_hash; st.rooms[idx].host_claimed = true; }
                else { st.rooms[idx].guest_claim_winner = winner; st.rooms[idx].guest_hash = battle_hash; st.rooms[idx].guest_claimed = true; }
                let hc = st.rooms[idx].host_claim_winner;
                if st.rooms[idx].host_claimed && st.rooms[idx].guest_claimed && hc != ZERO_ADDR
                    && st.rooms[idx].host_claim_winner == st.rooms[idx].guest_claim_winner
                    && st.rooms[idx].host_hash == st.rooms[idx].guest_hash {
                    let bank = st.rooms[idx].stake.saturating_mul(2);
                    st.rooms[idx].state = 3;
                    let mut out = ok(&st, owner); out.outbound_intents = alloc::vec![pay(hc, bank)]; return out; // bank SHELL -> winner
                }
                ok(&st, owner)
            }
            M_GET_ROOM => {
                let room_id = match take_u64(body, 0) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let mut out = ok(&st, owner);
                if input.message.has_callback_request() {
                    let mut cb = Vec::new();
                    match st.rooms.iter().find(|r| r.id == room_id) {
                        Some(r) => { put_addr(&mut cb, r.host); put_addr(&mut cb, r.guest); cb.push(r.mode); cb.extend_from_slice(&r.stake.to_le_bytes()); cb.push(r.naked as u8); cb.push(r.state); cb.extend_from_slice(&r.deadline.to_le_bytes()); }
                        None => { cb.extend_from_slice(&[0u8; ADDR_BYTES]); cb.extend_from_slice(&[0u8; ADDR_BYTES]); cb.push(0); cb.extend_from_slice(&0u128.to_le_bytes()); cb.push(0); cb.push(0); cb.extend_from_slice(&0u64.to_le_bytes()); }
                    }
                    out.callback_result_body = cb;
                }
                out
            }
            M_GET_ARENA_STATS => {
                let mut out = ok(&st, owner);
                if input.message.has_callback_request() { let mut cb = Vec::new(); cb.extend_from_slice(&(st.next_room_id.saturating_sub(1)).to_le_bytes()); cb.extend_from_slice(&st.open_rooms.to_le_bytes()); out.callback_result_body = cb; }
                out
            }
            _ => MessageOutput::failure(E_UNKNOWN_METHOD),
        }
    }
}

fn caller_address(c: Caller) -> AccountAddress {
    match c {
        Caller::Internal(a) => a,
        Caller::External(k) => AccountAddress { dapp_id: [0; 32], account_id: k }, // external has no account addr + can't carry stake; reads/owner only
    }
}

fn received_shell(input: &MessageInput<'_>) -> u128 {
    let mut total = 0u128;
    for c in input.extra.iter() { if c.currency_id == SHELL_CURRENCY_ID { total = total.saturating_add(c.amount); } }
    total
}

fn pay(destination: AccountAddress, amount: u128) -> OutboundIntent {
    OutboundIntent { input_index: 0, destination, fuel_fee_shells: OUTBOUND_FUEL, extra: alloc::vec![CurrencyAmount { currency_id: SHELL_CURRENCY_ID, amount }], method_id: RECEIVE_METHOD_ID, body: Vec::new() }
}
fn ok_with(mut out: MessageOutput, intent: OutboundIntent) -> MessageOutput { out.outbound_intents = alloc::vec![intent]; out }

fn abi_bytes(body: &[u8]) -> &[u8] { if body.len() >= 4 { if let Ok(l4) = body[0..4].try_into() { let len = u32::from_le_bytes(l4) as usize; if len == body.len() - 4 { return &body[4..]; } } } body }
fn take_u64(body: &[u8], pos: usize) -> Option<u64> { take_u64_at(body, pos) }
fn take_u64_at(body: &[u8], pos: usize) -> Option<u64> { Some(u64::from_le_bytes(body.get(pos..pos + 8)?.try_into().ok()?)) }
fn take_u128(body: &[u8], pos: usize) -> Option<u128> { Some(u128::from_le_bytes(body.get(pos..pos + 16)?.try_into().ok()?)) }
fn take_addr(body: &[u8], pos: usize) -> Option<AccountAddress> {
    let dapp = body.get(pos..pos + 32)?.try_into().ok()?; let acc = body.get(pos + 32..pos + 64)?.try_into().ok()?; Some(AccountAddress { dapp_id: dapp, account_id: acc })
}
fn put_addr(out: &mut Vec<u8>, a: AccountAddress) { out.extend_from_slice(&a.dapp_id); out.extend_from_slice(&a.account_id); }

fn ok(st: &State, owner: [u8; OWNER_KEY_BYTES]) -> MessageOutput { MessageOutput::success(StateUpdate::FullReplace(st.store(owner))) }

struct State { next_room_id: u64, open_rooms: u32, rooms: Vec<Room> }

impl State {
    fn load(state: &[u8]) -> Option<Self> {
        if state.len() < HEADER_BYTES { return None; }
        let next_room_id = u64::from_le_bytes(state[OWNER_KEY_BYTES..OWNER_KEY_BYTES + 8].try_into().ok()?);
        let open_rooms = u32::from_le_bytes(state[OWNER_KEY_BYTES + 8..OWNER_KEY_BYTES + 12].try_into().ok()?);
        let mut s = Self { next_room_id, open_rooms, rooms: Vec::new() };
        let mut r = Reader::new(&state[HEADER_BYTES..]);
        while r.pos < r.b.len() {
            let _tag = r.u8()?;
            let id = r.u64()?; let host = r.addr()?; let guest = r.addr()?; let mode = r.u8()?; let stake = r.u128()?; let naked = r.u8()? != 0; let stt = r.u8()?; let deadline = r.u64()?;
            let hcw = r.addr()?; let gcw = r.addr()?; let hh = r.u64()?; let gh = r.u64()?; let hcl = r.u8()? != 0; let gcl = r.u8()? != 0;
            s.rooms.push(Room { id, host, guest, mode, stake, naked, state: stt, deadline, host_claim_winner: hcw, guest_claim_winner: gcw, host_hash: hh, guest_hash: gh, host_claimed: hcl, guest_claimed: gcl });
        }
        Some(s)
    }
    fn store(&self, owner: [u8; OWNER_KEY_BYTES]) -> Vec<u8> {
        let mut out = Vec::new(); out.extend_from_slice(&owner); out.extend_from_slice(&self.next_room_id.to_le_bytes()); out.extend_from_slice(&self.open_rooms.to_le_bytes());
        for r in &self.rooms {
            out.push(1); out.extend_from_slice(&r.id.to_le_bytes()); put_addr(&mut out, r.host); put_addr(&mut out, r.guest); out.push(r.mode); out.extend_from_slice(&r.stake.to_le_bytes()); out.push(r.naked as u8); out.push(r.state); out.extend_from_slice(&r.deadline.to_le_bytes()); put_addr(&mut out, r.host_claim_winner); put_addr(&mut out, r.guest_claim_winner); out.extend_from_slice(&r.host_hash.to_le_bytes()); out.extend_from_slice(&r.guest_hash.to_le_bytes()); out.push(r.host_claimed as u8); out.push(r.guest_claimed as u8);
        }
        out
    }
}

struct Reader<'a> { b: &'a [u8], pos: usize }
impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self { Self { b, pos: 0 } }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> { let e = self.pos.checked_add(n)?; let s = self.b.get(self.pos..e)?; self.pos = e; Some(s) }
    fn u8(&mut self) -> Option<u8> { Some(self.take(1)?[0]) }
    fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    fn u128(&mut self) -> Option<u128> { Some(u128::from_le_bytes(self.take(16)?.try_into().ok()?)) }
    fn addr(&mut self) -> Option<AccountAddress> { let s = self.take(ADDR_BYTES)?; Some(AccountAddress { dapp_id: s[0..32].try_into().ok()?, account_id: s[32..64].try_into().ok()? }) }
}

avm_contract_sdk::export_message_contract!(PerimeterArena);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_currency_id_is_2() { assert_eq!(SHELL_CURRENCY_ID, 2); }
    #[test]
    fn store_load_roundtrip() {
        let owner = [7u8; OWNER_KEY_BYTES];
        let host = AccountAddress { dapp_id: [1u8; 32], account_id: [2u8; 32] };
        let guest = AccountAddress { dapp_id: [3u8; 32], account_id: [4u8; 32] };
        let room = Room { id: 1, host, guest, mode: 1, stake: 100u128, naked: false, state: 2, deadline: 999, host_claim_winner: host, guest_claim_winner: host, host_hash: 5, guest_hash: 5, host_claimed: true, guest_claimed: true };
        let st = State { next_room_id: 2, open_rooms: 0, rooms: alloc::vec![room] };
        let bytes = st.store(owner);
        let loaded = State::load(&bytes).expect("load");
        assert_eq!(loaded.next_room_id, 2); assert_eq!(loaded.rooms.len(), 1);
        assert_eq!(loaded.rooms[0].stake, 100u128); assert_eq!(loaded.rooms[0].host, host); assert_eq!(loaded.rooms[0].state, 2);
    }
}
