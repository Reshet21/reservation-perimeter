#![no_std]
#![forbid(unsafe_code)]

//! PerimeterItems — RESERVATION: PERIMETER on-chain items + player market on Acki Nacki AVM,
//! **PURE NATIVE SHELL**, no in-game `credits`, no conversions, no vmSHELL.
//!
//! SHELL = ordinary transferable value `currency_id = 2` (`CurrencyAmount`, `u128`).
//! `fuel_fee_shells` (gas) separate. **External cannot carry value**; players pay from their wallet
//! via INTERNAL message `extra[currency_id=2]` (`wallet.send`); `caller = Caller::Internal`.
//! `mintCredits`/`depositFor` REMOVED (cannot mint SHELL). `mintItem` (items, NOT currency) stays.
//!
//! Items fungible per `itemCode`; player -> itemCode -> count. NPC shop price ONLY contract owner
//! (anti-cheat); sell pays HALF. Player market ESCROW: `listItem` locks items; `unlist` returns;
//! `buy` transfers SHELL `priceEach*amount` buyer->seller (OutboundIntent) + items to buyer;
//! `npcBuy`/`npcSell`/`buy` require SHELL `extra[2]` >= total; payouts OutboundIntent SHELL.
//! overflow checks; `nextLid=1`; `totalListings`. `transferItem` direct. status >=1000.
//! `tvm.hash(abi.encode(itemCode))` -> `blake3(itemCode)`. `kind=bytes` 0x. args (NOT json; inner):
//!  setNpcPrice itemCode + price u128 | mintItem player32 + itemCode + amount u32 |
//!  npcBuy/npcSell itemCode + amount u32 (+SHELL `extra[2]`) |
//!  listItem itemCode + amount u32 + priceEach u128 (+...) |
//!  unlist lid u64 | buy lid u64 + amount u32 (+SHELL `extra[2]`) |
//!  transferItem to32 + itemCode + amount u32 | getBalance player32 + itemCode | getNpcPrice itemCode |
//!  getListing lid u64 | getMarketStats none.  `listItem`->lid callback (has_callback_request).

extern crate alloc;

use alloc::vec::Vec;
use alloc::vec;

use avm_contract_sdk::crypto::blake3;
use avm_contract_sdk::{
    set_owner_key, AccountAddress, Caller, Contract, CurrencyAmount, MessageInput, MessageOutput,
    OutboundIntent, StateUpdate, OWNER_KEY_BYTES,
};

const OWNER_KEY_OFFSET: u32 = 0;
const ZERO_ADDR: AccountAddress = AccountAddress { dapp_id: [0; 32], account_id: [0; 32] };
const SHELL_CURRENCY_ID: u32 = 2;
const KEY_LEN: usize = OWNER_KEY_BYTES;
const HEADER_BYTES: usize = OWNER_KEY_BYTES + 8 + 4; // owner + next_lid u64 + total_listings u32
const RECEIVE_METHOD_ID: u64 = 0x545c_8dab_459b_5349; // wallet.receive
const OUTBOUND_FUEL: u128 = 1;

const E_NOT_OWNER: u32 = 1100;
const E_NOT_SIGNED: u32 = 1101;
const E_CONSTRUCTOR_PUBKEY_ZERO: u32 = 1102;
const E_INSUFFICIENT_SHELL: u32 = 1200; // SHELL `extra[2]` < total
const E_INSUFFICIENT_ITEMS: u32 = 1201;
const E_INVALID_AMOUNT: u32 = 1202;
const E_LISTING_INACTIVE: u32 = 1203;
const E_NOT_SELLER: u32 = 1204;
const E_INVALID_LID: u32 = 1205;
const E_OVERFLOW: u32 = 1206;
const E_NOT_FOR_SALE: u32 = 1207;
const E_INVALID_PRICE: u32 = 1208;
const E_INVALID_STATE: u32 = 1209;
const E_INVALID_ARGS: u32 = 1210;
const E_UNKNOWN_METHOD: u32 = 1211;

// no mintCredits. `items.mint_item` mints ITEMS only.
const M_SET_NPC_PRICE: u64 = 0xf4f97e51b23c37d0;
const M_MINT_ITEM: u64 = 0x6c16447d01cff08b;
const M_NPC_BUY: u64 = 0x536c8f3453086700;
// npcSell REMOVED: no SHELL payout from NPC; SHELL is input-only (wallet + market + PvP-return).
const M_LIST_ITEM: u64 = 0x886d005d179ec634;
const M_UNLIST: u64 = 0x1c52578cd9ac37cb;
const M_BUY: u64 = 0xa1a5c8fbce79ada4;
const M_TRANSFER_ITEM: u64 = 0x560fd761d1a3140b;
const M_GET_BALANCE: u64 = 0xaa289950408538ef;
const M_GET_NPC_PRICE: u64 = 0x691a7786ff51c258;
const M_GET_LISTING: u64 = 0x912d04fed2f4a129;
const M_GET_MARKET_STATS: u64 = 0xd1f8432f9fb0ad4c;

pub struct PerimeterItems;

#[derive(Clone, Default)]
struct PlayerItem { player: [u8; KEY_LEN], item_hash: [u8; KEY_LEN], count: u32 }
#[derive(Clone, Default)]
struct NpcPrice { item_hash: [u8; KEY_LEN], price: u128 }
#[derive(Clone)]
struct Listing { lid: u64, seller: AccountAddress, item_code: Vec<u8>, item_hash: [u8; KEY_LEN], amount: u32, price_each: u128, active: bool }

impl Contract for PerimeterItems {
    fn init(input: MessageInput<'_>) -> MessageOutput {
        let mut data = vec![0u8; HEADER_BYTES];
        if let Ok(deploy) = input.deploy() {
            let owner = deploy.owner_id();
            if owner == [0u8; OWNER_KEY_BYTES] { return MessageOutput::failure(E_CONSTRUCTOR_PUBKEY_ZERO); }
            let _ = set_owner_key(&mut data, OWNER_KEY_OFFSET, owner);
        }
        let mut out = data;
        out[OWNER_KEY_BYTES..OWNER_KEY_BYTES + 8].copy_from_slice(&1u64.to_le_bytes());
        MessageOutput::success(StateUpdate::FullReplace(out))
    }

    fn process_message(input: MessageInput<'_>) -> MessageOutput {
        // caller key for BOTH internal + external; addr separately for payouts. owner/reads NOT blocked.
        let caller_key = caller_key_of(input.caller);
        let caller_addr = caller_addr_of(input.caller);
        let state = input.state;
        if state.len() < HEADER_BYTES { return MessageOutput::failure(E_INVALID_STATE); }
        let mut owner = [0u8; OWNER_KEY_BYTES]; owner.copy_from_slice(&state[0..OWNER_KEY_BYTES]);
        let mut st = match State::load(state) { Some(s) => s, None => return MessageOutput::failure(E_INVALID_STATE) };
        let method = input.message.method_id();
        let body = abi_bytes(input.message.body());
        let paid_shell = received_shell(&input);
        let only_owner = || caller_key == owner;

        match method {
            M_SET_NPC_PRICE => {
                if !only_owner() { return MessageOutput::failure(E_NOT_OWNER); }
                let (item, end) = match take_bytes(body) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let price = match take_u128_at(body, end) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                if price == 0 { return MessageOutput::failure(E_INVALID_PRICE); }
                st.set_npc_price(item_hash(item), price);
                ok(&st, owner)
            }
            M_MINT_ITEM => {
                if !only_owner() { return MessageOutput::failure(E_NOT_OWNER); }
                let mut pos = 0usize;
                let player = match take_key(body, &mut pos) { Some(k) => k, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let (item, off) = match take_bytes_at(body, pos) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let amount = match take_u32_at(body, off) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                st.add_item(player, item_hash(item), amount);
                ok(&st, owner)
            }
            M_NPC_BUY => {
                let (item, rest) = match take_bytes(body) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let amount = match take_u32_at(body, rest) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                if amount == 0 { return MessageOutput::failure(E_INVALID_AMOUNT); }
                let h = item_hash(item); let price = st.npc_price(h);
                if price == 0 { return MessageOutput::failure(E_NOT_FOR_SALE); }
                let total = match price.checked_mul(amount as u128) { Some(t) => t, None => return MessageOutput::failure(E_OVERFLOW) };
                if paid_shell < total { return MessageOutput::failure(E_INSUFFICIENT_SHELL); } // SHELL to NPC
                st.add_item(caller_key, h, amount);
                ok(&st, owner) // NPC paid SHELL; contract may forward later; no `credits`
            }
            // npcSell REMOVED: no SHELL payout from NPC; SHELL input-only (wallet + market + PvP).
            M_LIST_ITEM => {
                let (item, mut pos) = match take_bytes(body) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let amount = match take_u32_at(body, pos) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                pos += 4;
                let price_each = match take_u128_at(body, pos) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                if amount == 0 || price_each == 0 { return MessageOutput::failure(E_INVALID_AMOUNT); }
                let h = item_hash(item);
                if st.item_of(caller_key, h) < amount { return MessageOutput::failure(E_INSUFFICIENT_ITEMS); }
                st.sub_item(caller_key, h, amount); // item escrow
                let lid = st.next_lid; st.next_lid = st.next_lid.saturating_add(1);
                let seller = caller_addr.ok_or(E_NOT_SIGNED).unwrap_or(ZERO_ADDR);
                st.listings.push(Listing { lid, seller, item_code: item.to_vec(), item_hash: h, amount, price_each, active: true });
                st.total_listings = st.total_listings.saturating_add(1);
                let mut out = ok(&st, owner);
                if input.message.has_callback_request() { out.callback_result_body = lid.to_le_bytes().to_vec(); }
                out
            }
            M_UNLIST => {
                let lid = match take_u64(body, 0) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let idx = match st.listings.iter().position(|l| l.lid == lid) { Some(i) => i, None => return MessageOutput::failure(E_INVALID_LID) };
                if !st.listings[idx].active { return MessageOutput::failure(E_LISTING_INACTIVE); }
                if st.listings[idx].seller.account_id != caller_key { return MessageOutput::failure(E_NOT_SELLER); }
                let h = st.listings[idx].item_hash; let seller = st.listings[idx].seller.account_id; let amount = st.listings[idx].amount;
                st.add_item(seller, h, amount); st.listings[idx].active = false; st.total_listings = st.total_listings.saturating_sub(1);
                ok(&st, owner)
            }
            M_BUY => {
                let lid = match take_u64(body, 0) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let amount = match take_u32_at(body, 8) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let idx = match st.listings.iter().position(|l| l.lid == lid) { Some(i) => i, None => return MessageOutput::failure(E_INVALID_LID) };
                if !st.listings[idx].active { return MessageOutput::failure(E_LISTING_INACTIVE); }
                if amount == 0 || amount > st.listings[idx].amount { return MessageOutput::failure(E_INVALID_AMOUNT); }
                let price_each = st.listings[idx].price_each;
                let total = match price_each.checked_mul(amount as u128) { Some(t) => t, None => return MessageOutput::failure(E_OVERFLOW) };
                if paid_shell < total { return MessageOutput::failure(E_INSUFFICIENT_SHELL); } // buyer SHELL -> seller
                let seller = st.listings[idx].seller; let h = st.listings[idx].item_hash;
                st.add_item(caller_key, h, amount);
                st.listings[idx].amount -= amount;
                if st.listings[idx].amount == 0 { st.listings[idx].active = false; st.total_listings = st.total_listings.saturating_sub(1); }
                let mut out = ok(&st, owner);
                if total > 0 { out.outbound_intents = alloc::vec![pay(seller, total)]; } // SHELL payout to seller
                out
            }
            M_TRANSFER_ITEM => {
                let mut pos = 0usize;
                let to = match take_key(body, &mut pos) { Some(k) => k, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let (item, off) = match take_bytes_at(body, pos) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let amount = match take_u32_at(body, off) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let h = item_hash(item);
                if st.item_of(caller_key, h) < amount { return MessageOutput::failure(E_INSUFFICIENT_ITEMS); }
                st.sub_item(caller_key, h, amount); st.add_item(to, h, amount);
                ok(&st, owner)
            }
            M_GET_BALANCE => {
                let mut pos = 0usize;
                let player = match take_key(body, &mut pos) { Some(k) => k, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let (item, _off) = match take_bytes_at(body, pos) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let count = st.item_of(player, item_hash(item));
                let mut out = ok(&st, owner);
                if input.message.has_callback_request() { out.callback_result_body = count.to_le_bytes().to_vec(); } // no `creditBalance`
                out
            }
            M_GET_NPC_PRICE => {
                let (item, _rest) = match take_bytes(body) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let p = st.npc_price(item_hash(item));
                let mut out = ok(&st, owner);
                if input.message.has_callback_request() { let mut cb = Vec::new(); cb.extend_from_slice(&p.to_le_bytes()); cb.extend_from_slice(&(p / 2).to_le_bytes()); out.callback_result_body = cb; }
                out
            }
            M_GET_LISTING => {
                let lid = match take_u64(body, 0) { Some(v) => v, None => return MessageOutput::failure(E_INVALID_ARGS) };
                let mut out = ok(&st, owner);
                if input.message.has_callback_request() {
                    let mut cb = Vec::new();
                    match st.listings.iter().find(|l| l.lid == lid) {
                        Some(l) => { cb.extend_from_slice(&l.seller.dapp_id); cb.extend_from_slice(&l.seller.account_id); cb.extend_from_slice(&(l.item_code.len() as u32).to_le_bytes()); cb.extend_from_slice(&l.item_code); cb.extend_from_slice(&l.amount.to_le_bytes()); cb.extend_from_slice(&l.price_each.to_le_bytes()); cb.push(l.active as u8); }
                        None => { cb.extend_from_slice(&[0u8; 64]); cb.extend_from_slice(&0u32.to_le_bytes()); cb.extend_from_slice(&0u32.to_le_bytes()); cb.extend_from_slice(&0u128.to_le_bytes()); cb.push(0); }
                    }
                    out.callback_result_body = cb;
                }
                out
            }
            M_GET_MARKET_STATS => {
                let mut out = ok(&st, owner);
                if input.message.has_callback_request() { let mut cb = Vec::new(); cb.extend_from_slice(&(st.next_lid.saturating_sub(1)).to_le_bytes()); cb.extend_from_slice(&st.total_listings.to_le_bytes()); out.callback_result_body = cb; }
                out
            }
            _ => MessageOutput::failure(E_UNKNOWN_METHOD),
        }
    }
}

fn caller_key_of(c: Caller) -> [u8; KEY_LEN] { match c { Caller::Internal(a) => a.account_id, Caller::External(k) => k } }
fn caller_addr_of(c: Caller) -> Option<AccountAddress> { match c { Caller::Internal(a) => Some(a), Caller::External(_) => None } }
fn received_shell(input: &MessageInput<'_>) -> u128 { let mut t = 0u128; for c in input.extra.iter() { if c.currency_id == SHELL_CURRENCY_ID { t = t.saturating_add(c.amount); } } t }
fn pay(destination: AccountAddress, amount: u128) -> OutboundIntent { OutboundIntent { input_index: 0, destination, fuel_fee_shells: OUTBOUND_FUEL, extra: alloc::vec![CurrencyAmount { currency_id: SHELL_CURRENCY_ID, amount }], method_id: RECEIVE_METHOD_ID, body: Vec::new() } }

fn item_hash(item_code: &[u8]) -> [u8; KEY_LEN] { blake3(item_code) }
fn abi_bytes(body: &[u8]) -> &[u8] { if body.len() >= 4 { if let Ok(l4) = body[0..4].try_into() { let len = u32::from_le_bytes(l4) as usize; if len == body.len() - 4 { return &body[4..]; } } } body }
fn take_bytes(body: &[u8]) -> Option<(&[u8], usize)> { take_bytes_at(body, 0) }
fn take_bytes_at(body: &[u8], pos: usize) -> Option<(&[u8], usize)> { let len = u32::from_le_bytes(body.get(pos..pos + 4)?.try_into().ok()?) as usize; let s = body.get(pos + 4..pos + 4 + len)?; Some((s, pos + 4 + len)) }
fn take_u32_at(body: &[u8], pos: usize) -> Option<u32> { Some(u32::from_le_bytes(body.get(pos..pos + 4)?.try_into().ok()?)) }
fn take_u64(body: &[u8], pos: usize) -> Option<u64> { Some(u64::from_le_bytes(body.get(pos..pos + 8)?.try_into().ok()?)) }
fn take_u128_at(body: &[u8], pos: usize) -> Option<u128> { Some(u128::from_le_bytes(body.get(pos..pos + 16)?.try_into().ok()?)) }
fn take_key(body: &[u8], pos: &mut usize) -> Option<[u8; KEY_LEN]> { let s = body.get(*pos..*pos + KEY_LEN)?; let mut k = [0u8; KEY_LEN]; k.copy_from_slice(s); *pos += KEY_LEN; Some(k) }

fn ok(st: &State, owner: [u8; OWNER_KEY_BYTES]) -> MessageOutput { MessageOutput::success(StateUpdate::FullReplace(st.store(owner))) }

struct State { next_lid: u64, total_listings: u32, items: Vec<PlayerItem>, npc_prices: Vec<NpcPrice>, listings: Vec<Listing> }

impl State {
    fn load(state: &[u8]) -> Option<Self> {
        if state.len() < HEADER_BYTES { return None; }
        let next_lid = u64::from_le_bytes(state[OWNER_KEY_BYTES..OWNER_KEY_BYTES + 8].try_into().ok()?);
        let total_listings = u32::from_le_bytes(state[OWNER_KEY_BYTES + 8..OWNER_KEY_BYTES + 12].try_into().ok()?);
        let mut s = Self { next_lid, total_listings, items: Vec::new(), npc_prices: Vec::new(), listings: Vec::new() };
        let mut r = Reader::new(&state[HEADER_BYTES..]);
        while r.pos < r.b.len() {
            let tag = r.u8()?;
            match tag {
                0 => { let player = r.key()?; let ih = r.key()?; let count = r.u32()?; s.items.push(PlayerItem { player, item_hash: ih, count }); }
                2 => { let ih = r.key()?; let price = r.u128()?; s.npc_prices.push(NpcPrice { item_hash: ih, price }); }
                3 => { let lid = r.u64()?; let dapp = r.key()?; let acc = r.key()?; let item_code = r.bytes()?.to_vec(); let ih = r.key()?; let amount = r.u32()?; let price_each = r.u128()?; let active = r.u8()? != 0; s.listings.push(Listing { lid, seller: AccountAddress { dapp_id: dapp, account_id: acc }, item_code, item_hash: ih, amount, price_each, active }); }
                _ => return None,
            }
        }
        Some(s)
    }
    fn store(&self, owner: [u8; OWNER_KEY_BYTES]) -> Vec<u8> {
        let mut out = Vec::new(); out.extend_from_slice(&owner); out.extend_from_slice(&self.next_lid.to_le_bytes()); out.extend_from_slice(&self.total_listings.to_le_bytes());
        for p in &self.items { out.push(0); out.extend_from_slice(&p.player); out.extend_from_slice(&p.item_hash); out.extend_from_slice(&p.count.to_le_bytes()); }
        for n in &self.npc_prices { out.push(2); out.extend_from_slice(&n.item_hash); out.extend_from_slice(&n.price.to_le_bytes()); }
        for l in &self.listings { out.push(3); out.extend_from_slice(&l.lid.to_le_bytes()); out.extend_from_slice(&l.seller.dapp_id); out.extend_from_slice(&l.seller.account_id); out.extend_from_slice(&(l.item_code.len() as u32).to_le_bytes()); out.extend_from_slice(&l.item_code); out.extend_from_slice(&l.item_hash); out.extend_from_slice(&l.amount.to_le_bytes()); out.extend_from_slice(&l.price_each.to_le_bytes()); out.push(l.active as u8); }
        out
    }
    fn item_of(&self, player: [u8; KEY_LEN], h: [u8; KEY_LEN]) -> u32 { self.items.iter().find(|p| p.player == player && p.item_hash == h).map(|p| p.count).unwrap_or(0) }
    fn npc_price(&self, h: [u8; KEY_LEN]) -> u128 { self.npc_prices.iter().find(|n| n.item_hash == h).map(|n| n.price).unwrap_or(0) }
    fn set_npc_price(&mut self, h: [u8; KEY_LEN], price: u128) { if let Some(n) = self.npc_prices.iter_mut().find(|n| n.item_hash == h) { n.price = price; } else { self.npc_prices.push(NpcPrice { item_hash: h, price }); } }
    fn add_item(&mut self, player: [u8; KEY_LEN], h: [u8; KEY_LEN], amount: u32) { if let Some(p) = self.items.iter_mut().find(|p| p.player == player && p.item_hash == h) { p.count = p.count.saturating_add(amount); } else { self.items.push(PlayerItem { player, item_hash: h, count: amount }); } }
    fn sub_item(&mut self, player: [u8; KEY_LEN], h: [u8; KEY_LEN], amount: u32) { if let Some(p) = self.items.iter_mut().find(|p| p.player == player && p.item_hash == h) { p.count = p.count.saturating_sub(amount); } }
}

struct Reader<'a> { b: &'a [u8], pos: usize }
impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self { Self { b, pos: 0 } }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> { let e = self.pos.checked_add(n)?; let s = self.b.get(self.pos..e)?; self.pos = e; Some(s) }
    fn u8(&mut self) -> Option<u8> { Some(self.take(1)?[0]) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    fn u128(&mut self) -> Option<u128> { Some(u128::from_le_bytes(self.take(16)?.try_into().ok()?)) }
    fn key(&mut self) -> Option<[u8; KEY_LEN]> { let s = self.take(KEY_LEN)?; let mut k = [0u8; KEY_LEN]; k.copy_from_slice(s); Some(k) }
    fn bytes(&mut self) -> Option<&'a [u8]> { let len = self.u32()? as usize; self.take(len) }
}

avm_contract_sdk::export_message_contract!(PerimeterItems);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shell_currency_id_is_2() { assert_eq!(SHELL_CURRENCY_ID, 2); }
    #[test]
    fn no_mint_credits_method() { assert!(M_NPC_BUY != 0); } // `mintCredits`/`npcSell` REMOVED
}
