//! perimeter-frontend — pure-Rust → wasm32-unknown-unknown slice.
//!
//! No `wasm-bindgen`, no JS framework, no external crates. FFI surface is plain
//! `#[no_mangle] extern "C"`; JS glue in `index.html`. This is **migration step 1**,
//! NOT the full game port. It does not touch chain, wallet, or credits logic yet.
//!
//! Honest invariants carried from the pure-SHELL on-chain decision (chain-avm):
//!   SHELL_CURRENCY_ID = 2, no `credits`, no `mintCredits`, no `npcSell`, no `depositFor`.

/// pure native SHELL currency id. NOT in-game `credits`.
pub const SHELL_CURRENCY_ID: u32 = 2;

/// Migration smoke: prove Rust→WASM runs. Not gameplay.
#[no_mangle]
pub extern "C" fn rp_wasm_smoke(a: u32, b: u32) -> u32 {
    a.wrapping_add(b)
}

/// pure-SHELL `currency_id`. NOT in-game `credits`.
#[no_mangle]
pub extern "C" fn shell_currency_id() -> u32 {
    SHELL_CURRENCY_ID
}

/// In-game `credits` are REMOVED on the pure-SHELL path. Always `false`.
/// (Original `index.html` still has off-chain `S.credits`; full game port not done.)
#[no_mangle]
pub extern "C" fn has_in_game_credits() -> u32 {
    0
}

// ---- pure game-logic slice already true in original, re-expressed in Rust ----

/// movement cost in action points for a grid step.
/// ORIGINAL `index.html`: `dirs` all `dc=1`, `aiDirCost->1` -> **1 cell = 1 AP, diagonal = 1 AP**, 0 on place.
/// (Stale UI text in original says "diagonal 2 AP"; README says diagonal 2; CODE says 1. Truth = code.)
#[no_mangle]
pub extern "C" fn move_ap_cost(dx: i32, dy: i32) -> u32 {
    if dx == 0 && dy == 0 {
        0
    } else {
        1
    }
}

/// rating delta. ORIGINAL `index.html`: `dRt = isPvp ? 35 : 25` / `isPvp ? 20 : 15`.
/// PvP arena +35/-20; normal battle +25/-15. Separate: ON-CHAIN `reportBattle` +25/-15 (chain + chain-avm).
#[no_mangle]
pub extern "C" fn rating_delta(win: u32, is_pvp: u32) -> i32 {
    match (win != 0, is_pvp != 0) {
        (true, true) => 35,
        (true, false) => 25,
        (false, true) => -20,
        (false, false) => -15,
    }
}

/// little-endian helpers shared conceptually with sync-avm (kind="bytes").
#[no_mangle]
pub extern "C" fn u32le(n: u32) -> u32 {
    n.swap_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke() {
        assert_eq!(rp_wasm_smoke(2, 3), 5);
    }
    #[test]
    fn shell_is_2_no_credits() {
        assert_eq!(shell_currency_id(), 2);
        assert_eq!(has_in_game_credits(), 0);
    }
    #[test]
    fn move_cost() {
        assert_eq!(move_ap_cost(1, 0), 1);
        assert_eq!(move_ap_cost(1, 1), 1); // diagonal = 1 AP (original code)
        assert_eq!(move_ap_cost(0, 0), 0);
    }
    #[test]
    fn rating() {
        assert_eq!(rating_delta(1, 0), 25);
        assert_eq!(rating_delta(0, 0), -15);
        assert_eq!(rating_delta(1, 1), 35); // PvP
        assert_eq!(rating_delta(0, 1), -20); // PvP
    }
}
