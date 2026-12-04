/**
 * sync-avm.mjs — client for Reservation: Perimeter on Acki Nacki **AVM (Core-WASM V2)**.
 *
 * Original `chain/sync.mjs` used `@tvmsdk` (TVM). AVM has NO TVM SDK inside a contract; the
 * proven path is `avm-local-stand network-call` / `network-deploy` (AVM CLI). This file is a
 * thin Node wrapper. **Secret key material is never printed.**
 *
 * Requires: `avm-local-stand` + `avm-contract-build` on PATH, `jq`, an ed25519 key file
 *   KEY  (`{"public","secret"}` or 32-byte seed hex), PKG (package-owner key) for network-deploy.
 *
 * Env:
 *   AVM_NODE        default http://94.156.178.12:8602            (Shellnet-AVM)
 *   AVM_PROFILE     default $AVM_SDK_HOME/current/profiles/wasmtime-release-profile.v1
 *   RP_CONTRACT     PerimeterProfiles address dapp:account
 *   RP_ITEMS        PerimeterItems address dapp:account
 *   RP_ARENA        PerimeterArena address dapp:account
 *   KEY             signer key file (owner)                       (default ./owner.key)
 *   KEY_PKG         package-owner key file for deploy             (default ./package-owner.key)
 *   FUEL            --fuel-fee-shells reserve                     (default 100000)
 *
 * Args are canonical `kind="bytes"` = `0x` hex (+ inner layout our contracts parse);
 * method ids = blake3(name)[:8] LE; `--args-json null` for no-arg methods. NOT the original
 * Solidity json `{nick,win,...}` — see chain-avm/Perimeter*\/src/lib.rs arg layouts.
 *
 * NOTE: only `perimeter.get_stats` (and wallet e2e) are smoke-proven on Shellnet-AVM.
 * Everything else mirrors the contract ABI but is not testnet-verified. This scaffold does
 * NOT reproduce original `runGet` free-view reads: AVM has no free getters; reads use
 * `callback_result_body` only with callback request, else `avm-local-stand inspect`.
 */
import { execFileSync } from "node:child_process";
import { readFileSync, existsSync } from "node:fs";

const AVM_NODE = process.env.AVM_NODE || "http://94.156.178.12:8602";
const AVM_SDK_HOME = process.env.AVM_SDK_HOME || `${process.env.HOME}/.local/share/avm-sdk`;
const PROFILE = process.env.AVM_PROFILE || `${AVM_SDK_HOME}/current/profiles/wasmtime-release-profile.v1`;
const FUEL = process.env.FUEL || "100000";
const KEY = process.env.KEY || new URL("./owner.key", import.meta.url).pathname;
const KEY_PKG = process.env.KEY_PKG || new URL("./package-owner.key", import.meta.url).pathname;
const RP_CONTRACT = process.env.RP_CONTRACT; // PerimeterProfiles dapp:account
const RP_ITEMS = process.env.RP_ITEMS;       // PerimeterItems dapp:account
const RP_ARENA = process.env.RP_ARENA;       // PerimeterArena dapp:account

const ART = {
  profiles: `${AVM_SDK_HOME}/current`, // note: artifacts live next to your build output; override paths below
};

function sh(args) {
  // Never log `args` containing key paths' CONTENTS; key files stay on disk.
  return execFileSync("avm-local-stand", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
}

function need(name, val) {
  if (!val) { console.error(`Set env ${name}`); process.exit(1); }
  return val;
}

function hexUtf8(s) { return "0x" + Buffer.from(s, "utf8").toString("hex"); }
function u32(n) { const b = Buffer.alloc(4); b.writeUInt32LE(n >>> 0); return b.toString("hex"); }
function u64(n) { const b = Buffer.alloc(8); b.writeBigUInt64LE(BigInt(n)); return b.toString("hex"); }
function key32(pub) { return String(pub).replace(/^0x/, "").padStart(64, "0").slice(0, 64); }

/** network-call; `argsJson` is `null` or a JSON string; `kind=bytes` wants `0x`. */
function call(address, method, argsJson, { key = KEY } = {}) {
  if (!existsSync(key)) { console.error("Missing key file (not printing it)."); process.exit(1); }
  // kind="bytes" wants a JSON string "0x..."; no-arg methods take `null`.
  const aj = argsJson === "null" ? "null" : JSON.stringify(argsJson);
  const out = sh([
    "network-call", "--endpoint", AVM_NODE, "--wasmtime-profile", PROFILE,
    "--key", key, "--address", address, "--acab", need("ACAB", process.env.ACAB),
    "--method", method, "--args-json", aj, "--fuel-fee-shells", FUEL,
  ]);
  return JSON.parse(out);
}

const [cmd, ...args] = process.argv.slice(2);
try {
  switch (cmd) {
    // ---- PerimeterProfiles ----
    case "profile": {
      const nick = args[0] || "Stalker";
      // perimeter.create_profile kind=bytes: `0x` + raw nick
      console.log(JSON.stringify(call(need("RP_CONTRACT", RP_CONTRACT), "perimeter.create_profile", hexUtf8(nick)), null, 2));
      break;
    }
    case "battle": {
      const win = args[0] === "win" ? "01" : "00";
      const hash = BigInt(args[1] || "0");
      // perimeter.report_battle kind=bytes: win u8 + battleHash u64 LE
      const body = "0x" + win + u64(hash);
      console.log(JSON.stringify(call(need("RP_CONTRACT", RP_CONTRACT), "perimeter.report_battle", body), null, 2));
      break;
    }
    case "bind":
      console.log(JSON.stringify(call(need("RP_CONTRACT", RP_CONTRACT), "perimeter.bind_wallet", hexUtf8(args[0] || "")), null, 2));
      break;
    case "save": {
      const blob = readFileSync(args[0], "utf8");
      if (Buffer.byteLength(blob) > 32768) { console.error("save > 32768 bytes"); process.exit(1); }
      console.log(JSON.stringify(call(need("RP_CONTRACT", RP_CONTRACT), "perimeter.save_game", hexUtf8(blob)), null, 2));
      break;
    }
    case "read":
      console.log("AVM has no free getter; use `avm-local-stand inspect`, or call perimeter.get_* with callback request.");
      console.log(JSON.stringify(call(need("RP_CONTRACT", RP_CONTRACT), "perimeter.get_stats", "null"), null, 2));
      break;

    // ---- PerimeterItems ----
    case "items-mint-item": // owner only: items.mint_item player key32 + itemCode len+ + amount u32
      console.log(JSON.stringify(call(need("RP_ITEMS", RP_ITEMS), "items.mint_item",
        "0x" + key32(args[0]) + u32(Buffer.byteLength(args[1] || "")) + Buffer.from(args[1] || "", "utf8").toString("hex") + u32(Number(args[2] || 1))), null, 2));
      break;
    case "npc-buy":
      console.log(JSON.stringify(call(need("RP_ITEMS", RP_ITEMS), "items.npc_buy",
        "0x" + u32(Buffer.byteLength(args[0] || "")) + Buffer.from(args[0] || "", "utf8").toString("hex") + u32(Number(args[1] || 1))), null, 2));
      break;
    case "market":
      console.log(JSON.stringify(call(need("RP_ITEMS", RP_ITEMS), "items.get_market_stats", "null"), null, 2));
      break;

    // ---- PerimeterArena ----
    case "room-create": {
      const mode = Number(args[0] || 1), stake = BigInt(args[1] || 0), naked = args[2] === "true" ? "01" : "00";
      console.log(JSON.stringify(call(need("RP_ARENA", RP_ARENA), "arena.create_room", "0x" + mode.toString(16).padStart(2, "0") + u64(stake) + naked), null, 2));
      break;
    }
    case "room-join":
      console.log(JSON.stringify(call(need("RP_ARENA", RP_ARENA), "arena.join_room", "0x" + u64(Number(args[0] || 0))), null, 2));
      break;
    case "room-result": {
      // arena.commit_result roomId u64 + winner key32 + battleHash u64
      const body = "0x" + u64(Number(args[0] || 0)) + key32(args[1]) + u64(BigInt(args[2] || "0"));
      console.log(JSON.stringify(call(need("RP_ARENA", RP_ARENA), "arena.commit_result", body), null, 2));
      break;
    }
    case "rooms":
      console.log(JSON.stringify(call(need("RP_ARENA", RP_ARENA), "arena.get_arena_stats", "null"), null, 2));
      break;

    default:
      console.log(`scaffold (AVM): profile | battle | bind | save | read | items-mint-item | npc-buy | market | room-create | room-join | room-result | rooms`);
      console.log(`artifacts from avm-contract-build; set ACAB per call; key files stay private.`);
  }
} catch (e) {
  console.error("error:", e?.message || String(e));
  process.exitCode = 1;
}

void ART; // reserved
