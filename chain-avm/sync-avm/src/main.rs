//! sync-avm — pure-Rust CLI for Reservation: Perimeter on Acki Nacki **AVM (Core-WASM V2)**.
//!
//! Drop-in replacement for `chain-avm/sync-avm.mjs` (Node). No `@tvmsdk`, no Node, no npm.
//!
//! Proven path (gosh-sh/avm-sdk, AVM SDK 0.6.8): shell out to `avm-local-stand network-call`
//! / `network-deploy` (a Rust binary). Args are canonical `kind="bytes"` = JSON `"0x"+hex`
//! (+ inner layout our contracts parse); `null` for no-arg methods.
//! `method_id = blake3(name)[:8] LE` — computed by `avm-local-stand`, not here.
//!
//! **Secret key material is never printed.** Key files stay on disk.
//!
//! Requires `avm-local-stand` on PATH. Env (same as scaffold):
//!   AVM_NODE      default http://94.156.178.12:8602   (Shellnet-AVM)
//!   AVM_SDK_HOME  default $HOME/.local/share/avm-sdk
//!   AVM_PROFILE   default $AVM_SDK_HOME/current/profiles/wasmtime-release-profile.v1
//!   RP_CONTRACT   PerimeterProfiles dapp:account
//!   RP_ITEMS      PerimeterItems    dapp:account
//!   RP_ARENA      PerimeterArena    dapp:account
//!   KEY           signer key file (owner)   default ./owner.key
//!   KEY_PKG       package-owner key file    default ./package-owner.key
//!   ACAB          contract code ACAB file (REQUIRED per call, passed to avm-local-stand)
//!   FUEL          --fuel-fee-shells reserve default 100000
//!
//! NOTE (honest, mirrors scaffold): this is a bounded CLI port. It does NOT reproduce
//! free-view reads; `read` uses `perimeter.get_stats` with callback request, else
//! `avm-local-stand inspect`. Only `perimeter.get_stats` (and wallet e2e) were smoke-proven;
//! everything else mirrors the contract ABI but is not testnet-verified here.
//! This CLI signs with a LOCAL owner key file; **Acki Nacki Wallet signing is the in-game
//! path (checkpoint CHOICE A) and is separate**, not wired here.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{exit, Command};

const SHELL_CURRENCY_ID: u32 = 2; // pure native SHELL. No credits. (documentation invariant)

fn env_or(key: &str, default: &str) -> String {
    env::var(key).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| default.to_string())
}

fn home() -> String {
    env::var("HOME").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| ".".to_string())
}

fn need(name: &str, val: Option<String>) -> String {
    match val {
        Some(v) if !v.is_empty() => v,
        _ => {
            eprintln!("Set env {name}");
            exit(1);
        }
    }
}

// ---- little-endian helpers (kind="bytes") ----
fn u32le(n: u32) -> String {
    n.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect()
}
fn u64le(n: u64) -> String {
    n.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect()
}
fn hex_utf8(s: &str) -> String {
    s.as_bytes().iter().map(|b| format!("{b:02x}")).collect()
}
fn key32(pub_: &str) -> String {
    let stripped = pub_.strip_prefix("0x").unwrap_or(pub_);
    let mut s = stripped.to_string();
    while s.len() < 64 {
        s.insert(0, '0');
    }
    s.truncate(64);
    s
}
/// `kind="bytes"` JSON for a `0x`-hex string, or `null`. Hex needs no JSON escaping.
fn args_json(hex0x: Option<&str>) -> String {
    match hex0x {
        None => "null".to_string(),
        Some(h) => format!("\"{h}\""),
    }
}
fn parse_u64(s: &str) -> Result<u64, String> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|e| format!("bad u64 hex '{t}': {e}"))
    } else {
        t.parse::<u64>().map_err(|e| format!("bad u64 '{t}': {e}"))
    }
}

struct Cfg {
    avm_node: String,
    profile: String,
    fuel: String,
    key: String,
    /// Reserved for `network-deploy` (mirrors `KEY_PKG` in sync-avm.mjs); not used by `network-call`.
    #[allow(dead_code)]
    key_pkg: String,
    acab: String,
    rp_contract: Option<String>,
    rp_items: Option<String>,
    rp_arena: Option<String>,
}

impl Cfg {
    fn from_env() -> Self {
        let sdk_home = env_or("AVM_SDK_HOME", &format!("{}/.local/share/avm-sdk", home()));
        let profile = env_or(
            "AVM_PROFILE",
            &format!("{sdk_home}/current/profiles/wasmtime-release-profile.v1"),
        );
        Cfg {
            avm_node: env_or("AVM_NODE", "http://94.156.178.12:8602"),
            profile,
            fuel: env_or("FUEL", "100000"),
            key: env_or("KEY", "./owner.key"),
            key_pkg: env_or("KEY_PKG", "./package-owner.key"),
            acab: env::var("ACAB").unwrap_or_default(),
            rp_contract: env::var("RP_CONTRACT").ok().filter(|s| !s.is_empty()),
            rp_items: env::var("RP_ITEMS").ok().filter(|s| !s.is_empty()),
            rp_arena: env::var("RP_ARENA").ok().filter(|s| !s.is_empty()),
        }
    }
}

/// Run `avm-local-stand`; capture output; never log key contents.
fn sh(args: &[String]) -> Result<String, String> {
    // Never log `args` containing key paths' CONTENTS; key files stay on disk.
    let out = Command::new("avm-local-stand")
        .args(args)
        .output()
        .map_err(|e| format!("failed to spawn avm-local-stand: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "avm-local-stand exited {}: {}",
            out.status.code().map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn call(cfg: &Cfg, address: &str, method: &str, args_json: &str, key: &str) -> Result<String, String> {
    if !Path::new(key).exists() {
        return Err("Missing key file (not printing it).".to_string());
    }
    let acab = need("ACAB", Some(cfg.acab.clone()));
    // kind="bytes": `0x...` JSON string; no-arg methods take `null`.
    let args = vec![
        "network-call".to_string(),
        "--endpoint".into(), cfg.avm_node.clone(),
        "--wasmtime-profile".into(), cfg.profile.clone(),
        "--key".into(), key.to_string(),
        "--address".into(), address.to_string(),
        "--acab".into(), acab,
        "--method".into(), method.to_string(),
        "--args-json".into(), args_json.to_string(),
        "--fuel-fee-shells".into(), cfg.fuel.clone(),
    ];
    sh(&args)
}

fn main() {
    let cfg = Cfg::from_env();
    let argv: Vec<String> = env::args().skip(1).collect();
    let cmd = argv.first().cloned().unwrap_or_default();
    let args: Vec<String> = argv.iter().skip(1).cloned().collect();

    let result = run(&cfg, &cmd, &args);
    match result {
        Ok(out) => {
            let out = out.trim_end();
            if !out.is_empty() {
                println!("{out}");
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            exit(1);
        }
    }
}

fn run(cfg: &Cfg, cmd: &str, args: &[String]) -> Result<String, String> {
    let key = cfg.key.as_str();
    match cmd {
        // ---- PerimeterProfiles ----
        "profile" => {
            let nick = args.first().cloned().unwrap_or_else(|| "Stalker".to_string());
            let addr = need("RP_CONTRACT", cfg.rp_contract.clone());
            // perimeter.create_profile kind=bytes: `0x` + raw nick
            let body = format!("0x{}", hex_utf8(&nick));
            call(cfg, &addr, "perimeter.create_profile", &args_json(Some(&body)), key)
        }
        "battle" => {
            let win = if args.first().map(|s| s.as_str()) == Some("win") { "01" } else { "00" };
            let hash = parse_u64(args.get(1).map(|s| s.as_str()).unwrap_or("0"))?;
            let addr = need("RP_CONTRACT", cfg.rp_contract.clone());
            // perimeter.report_battle kind=bytes: win u8 + battleHash u64 LE
            let body = format!("0x{win}{}", u64le(hash));
            call(cfg, &addr, "perimeter.report_battle", &args_json(Some(&body)), key)
        }
        "bind" => {
            let addr = need("RP_CONTRACT", cfg.rp_contract.clone());
            let target = args.first().cloned().unwrap_or_default();
            let body = format!("0x{}", hex_utf8(&target));
            call(cfg, &addr, "perimeter.bind_wallet", &args_json(Some(&body)), key)
        }
        "save" => {
            let addr = need("RP_CONTRACT", cfg.rp_contract.clone());
            let path = args.first().ok_or("save <file>")?;
            let blob = fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
            if blob.as_bytes().len() > 32768 {
                return Err("save > 32768 bytes".to_string());
            }
            let body = format!("0x{}", hex_utf8(&blob));
            call(cfg, &addr, "perimeter.save_game", &args_json(Some(&body)), key)
        }
        "read" => {
            let addr = need("RP_CONTRACT", cfg.rp_contract.clone());
            let note = "AVM has no free getter; use `avm-local-stand inspect`, or call perimeter.get_* with callback request.\n";
            let out = call(cfg, &addr, "perimeter.get_stats", &args_json(None), key)?;
            Ok(format!("{note}{out}"))
        }

        // ---- PerimeterItems ----
        "items-mint-item" => {
            // owner only: items.mint_item player key32 + itemCode len u32 + + amount u32
            let addr = need("RP_ITEMS", cfg.rp_items.clone());
            let player = args.first().cloned().unwrap_or_default();
            let item = args.get(1).cloned().unwrap_or_default();
            let amount: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
            let body = format!(
                "0x{}{}{}{}",
                key32(&player),
                u32le(item.as_bytes().len() as u32),
                hex_utf8(&item),
                u32le(amount)
            );
            call(cfg, &addr, "items.mint_item", &args_json(Some(&body)), key)
        }
        "npc-buy" => {
            let addr = need("RP_ITEMS", cfg.rp_items.clone());
            let item = args.first().cloned().unwrap_or_default();
            let amount: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
            let body = format!("0x{}{}{}", u32le(item.as_bytes().len() as u32), hex_utf8(&item), u32le(amount));
            call(cfg, &addr, "items.npc_buy", &args_json(Some(&body)), key)
        }
        "market" => {
            let addr = need("RP_ITEMS", cfg.rp_items.clone());
            call(cfg, &addr, "items.get_market_stats", &args_json(None), key)
        }

        // ---- PerimeterArena ----
        "room-create" => {
            let addr = need("RP_ARENA", cfg.rp_arena.clone());
            let mode: u32 = args.first().and_then(|s| s.parse().ok()).unwrap_or(1);
            let stake = parse_u64(args.get(1).map(|s| s.as_str()).unwrap_or("0"))?;
            let naked = if args.get(2).map(|s| s.as_str()) == Some("true") { "01" } else { "00" };
            // arena.create_room mode u8 + stake u64 LE + naked u8
            let body = format!("0x{:02x}{}{naked}", mode & 0xff, u64le(stake));
            call(cfg, &addr, "arena.create_room", &args_json(Some(&body)), key)
        }
        "room-join" => {
            let addr = need("RP_ARENA", cfg.rp_arena.clone());
            let room = parse_u64(args.first().map(|s| s.as_str()).unwrap_or("0"))?;
            let body = format!("0x{}", u64le(room));
            call(cfg, &addr, "arena.join_room", &args_json(Some(&body)), key)
        }
        "room-result" => {
            let addr = need("RP_ARENA", cfg.rp_arena.clone());
            let room = parse_u64(args.first().map(|s| s.as_str()).unwrap_or("0"))?;
            let winner = args.get(1).cloned().unwrap_or_default();
            let hash = parse_u64(args.get(2).map(|s| s.as_str()).unwrap_or("0"))?;
            // arena.commit_result roomId u64 + winner key32 + battleHash u64
            let body = format!("0x{}{}{}", u64le(room), key32(&winner), u64le(hash));
            call(cfg, &addr, "arena.commit_result", &args_json(Some(&body)), key)
        }
        "rooms" => {
            let addr = need("RP_ARENA", cfg.rp_arena.clone());
            call(cfg, &addr, "arena.get_arena_stats", &args_json(None), key)
        }

        _ => Ok(usage()),
    }
}

fn usage() -> String {
    let mut s = String::new();
    s.push_str("sync-avm (pure Rust, no Node) — Acki Nacki AVM CLI\n");
    s.push_str("profile | battle | bind | save | read | items-mint-item | npc-buy | market | room-create | room-join | room-result | rooms\n");
    s.push_str("artifacts from avm-contract-build; set ACAB per call; key files stay private; no secrets printed.\n");
    s.push_str(&format!("pure SHELL currency_id={SHELL_CURRENCY_ID}; no credits; no npcSell; no mintCredits; no depositFor.\n"));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn u32le_layout() {
        assert_eq!(u32le(1), "01000000");
        assert_eq!(u32le(0x12345678), "78563412");
    }

    #[test]
    fn u64le_layout() {
        assert_eq!(u64le(1), "0100000000000000");
        assert_eq!(u64le(0x1a2b3c4d), "4d3c2b1a00000000");
    }

    #[test]
    fn hex_utf8_roundtrip_ascii() {
        assert_eq!(hex_utf8("Stalker"), "5374616c6b6572");
        assert_eq!(hex_utf8("ak47"), "616b3437");
    }

    #[test]
    fn key32_pads_and_truncates() {
        assert_eq!(key32("0xabc"), format!("{}{}", "0".repeat(61), "abc"));
        assert_eq!(key32("abc").len(), 64);
        let long = "f".repeat(80);
        assert_eq!(key32(&long), "f".repeat(64));
    }

    #[test]
    fn args_json_null_and_0x_string() {
        assert_eq!(args_json(None), "null");
        assert_eq!(args_json(Some("0xdeadbeef")), "\"0xdeadbeef\"");
    }

    #[test]
    fn parse_u64_dec_and_hex() {
        assert_eq!(parse_u64("0").unwrap(), 0);
        assert_eq!(parse_u64("123").unwrap(), 123);
        assert_eq!(parse_u64("0x1a2b3c4d").unwrap(), 0x1a2b3c4d);
        assert!(parse_u64("nope").is_err());
    }

    #[test]
    fn shell_currency_is_2() {
        assert_eq!(SHELL_CURRENCY_ID, 2);
    }
}
