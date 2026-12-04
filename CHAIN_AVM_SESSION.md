# RESERVATION: PERIMETER — AVM session checkpoint

**Mode:** pohuy `full`. **Repo:** `reservation-perimeter`, `C:\Users\Анастасия\reservation-perimeter`, git.
**Branch:** `main` (origin, untouched) + **`avm`** pushed `https://github.com/Reshet21/reservation-perimeter/pull/new/avm`.
**Original `chain/` NOT removed. `index.html` NOT rewired. NOT merged `avm`→`main`. NOT committed extras.** 

---

## DECISIONS (locked in, not re-litigating)

- **Blockchain: Acki Nacki AVM (gosh-sh/avm-sdk, SDK 0.6.8, Core-WASM V2, Rust→wasm32).** Not TVM-Solidity. Not crates.io `avm-contract-sdk`.
- **Currency: PURE NATIVE SHELL `currency_id=2`, `u128`. NO `credits`, NO `mintCredits`, NO `depositFor`, NO `npcSell`, NO NPC rewards, NO `mint`(SHELL), NO `withdraw`, NO conversions.** `mintItem` (items, not money) stays. `fuel_fee_shells` separate from value.
- **SHELL sources (only):** (1) deposit from AN Wallet `wallet.send`, (2) player market `listItem→buy`, (3) **`PerimeterArena` PvP KEPT** — stake own SHELL, `commitResult`→`stake*2`→winner + `cancelRoom`/`timeoutRoom` refunds (transfer, not mint). 
- **NPC shop `npcBuy` consumables for SHELL, no payout.** Prices to be set by user later. 
- **`PerimeterProfiles` rating/wins/losses/hash/save/wallet-bind NOT currency.** 
- **`caller_key`** (`Caller::Internal.account_id`||`Caller::External(key)`, for key + `only_owner`, NOT blocked) + **`caller_addr`** (`Internal→AccountAddress` for host/seller/winner + `OutboundIntent`, `E_INSUFFICIENT_SHELL` if no `extra[2]`). 
- **`kind="bytes"` = JSON-string `"0x"+hex` + optional u32 len + inner. `method_id=blake3(name)[:8] LE`. `owner_key_offset=0`. `has_callback_request`. `OutboundIntent`+`CurrencyAmount{currency_id=2,amount}`+`method_id=wallet.receive 0x545c8dab459b5349`. status>=1000.** 
- **AVM reality:** external NO value (`ExternalValueNotAllowed`), external only `owner`; users `Internal`. NO `gosh.cnvrtshellq`/`vmSHELL`. same-DApp `local-free` + chargeable + `storage rent` + `code pub 1000 SHELL/40KiB` + burn `fuel`. NO `DappConfig`/`is_unlimit`. **`gasless relayer` possible but NOT built-in.** 
- **Acki Nacki `Accumulator Contract`** (protocol, `docs.ackinacki.com/tokenomics`, `dev.ackinacki.com/accumulator-contract-system`): payments for SHELL + backing stables→Accumulator, **NACKL holders proportional + `redeemNACKL` burn→claim.** **Contract does NOT feed it directly.** **SHELL `currency_id=2`, NACKL `currency_id=1`.** `SHELL`→game `currency_id=2`.
- **AN Wallet** `window.anWallet` + `BeeConnect` `@teamgosh/bee-sdk` `create_shared_key_session`/`wait_wallet_hello`, `mvsystem`, **NOT sign arbitrary**; AVM `wallet`. 
- **CHOICE: (A) direct AN Wallet→AVM `wallet.send`.** (B `gasless relayer` fallback if `mvsystem` can't.) 

---

## WHERE WE STOPPED

- **Big task:** make **online + on-chain AVM pure-SHELL working build + AN Wallet.** 
- **`index.html` NOT rewired.** On-chain inside `index.html` still **`@tvmsdk`+Shellnet-TVM + original `chain/sync.mjs` + `shellnet.ackinacki.org/graphql`, `mintCredits`,`depositFor`,`npcSell`, original `0x::`/`::` addresses.** 
- **`sync-avm.mjs` = NODE CLI scaffold** (`execFileSync avm-local-stand network-call`, `network-deploy`, key files, `kind=bytes` JSON `"0x"`, `json.stringify`, no secrets, `PERIMETER...`). **NOT browser.** `index.html` (browser) can't call `avm-local-stand`. `npcSell` still referenced in scaffold? need re-check + `mint-credits`. 
- **AVM contracts ready** (`chain-avm/Perimeter*`). 

## NEXT (resume)

1. `index.html`→`sync-avm` **browser AVM layer**, `@tvmsdk`→remove, `chain/sync.mjs`→AVM, `window.anWallet`→**AN Wallet→AVM `wallet.send`**. 
2. **AVM addresses `dapp:account`, `shellnet.ackinacki.org` AVM `/v2/account`+`avm_events`, `network-call http://94.156.178.12:8602`.** 
3. **pure-SHELL `currency_id=2`, no `credits`, no `npcSell`/`mintCredits`/`depositFor`, PvP `commitResult`+`wallet`, `OutboundIntent`, `has_callback_request`.** 
4. **AN Wallet AVM `wallet.send` verify on Shellnet-AVM.** 
5. **`sync-avm`→browser.** 
6. **merge `avm`→`main`, GitHub Pages `pages.yml`, secrets, `gh` auth.** 

## NOT DONE / NOT GREEN (honest)

- `cargo test`+`avm-contract-build`+`cargo`-lock **green**, Shellnet-AVM `active`+`consumed`. 
- **NOT full PvP `commitResult`+`OutboundIntent`+`wallet.send` end-to-end testnet; `has_callback_request`; local-free/chargeable; storage; burn; `u128`-staking.** 
- **`deploy-avm.yml`,`pages.yml` NOT verified GitHub Actions. `deploy.yml` original NOT touched. NOT merged. Pages NOT enabled.** 
- **`avm-contract-sdk` NOT crates.io; `path` sibling `avm-sdk`.** 
- `sync-avm` scaffold. `npcSell` removed in contracts. **`chain/` NOT removed.** 
- original offline works. NOT mainnet. 

---

## Ubuntu / AVM toolchain (installed in WSL2, verified)

Windows admin; **WSL2 Ubuntu 26.04.1** `wsl -d Ubuntu -u root`; **AVM SDK 0.6.8** `avm-dev-11451d4a83c8-sdk-072352bac1c6` `scripts/install.sh` verified, `avm-contract-build`+`avm-local-stand`; `avm-local-stand smoke passed`; **Rust 1.99.1 + wasm32-unknown-unknown**; `gh` `jq` python3.14; Shellnet-AVM `http://94.156.178.12:8602` + `https://shellnet.ackinacki.org`. **Shellnet-TVM separate.** `gh` NOT authed. 

## WSL troubleshooting (what bit us)

`wsl --install`, `wsl -l -v`, `wsl -d Ubuntu -u root`, **kill stuck wsl + `wsl --shutdown`, output→file UTF-8, NOT PowerShell for UTF-8/BOM, PS escape=backtick NOT `\`, `cmd /c`, `\$`, avoid `&`/`:` quoting, write scripts `write`, no `2>&1`, `/v2/account` big boc slow `-m 60`, `curl`, `grep` not on Windows→`Select-String`.** 

## key testnet addresses (no secrets; keys in WSL `/root/avm-run-1`,`/root/*`, never printed/committed)

PerimeterProfiles `5877eaa33956fb7b63487703a5cb9f36c83b07c26a44b8d93f5e4b1a04127332:...`; PerimeterItems `18f6f1e74bff84c3ca915ea238b7706b4e2d230ed010cdae9f0f0557a2a97f23:...`; PerimeterArena `f7d0a0cd6826a9d0b1236210bcb519102a92307214d5b0642fc225c12e40ba9c` — see exact `address` in log `C:\Users\Анастасия\AppData\Local\Temp\opencode\avm_shellnet_ia.log`. `code_hash` see logs. owner pubkey `52e7f0389a24e827aa5bf7bb4af0281f6f340236acbe25db1f66de8f88ae0b9f`. 

---

**Resume phrase:** «продолжи AVM pure-SHELL + AN Wallet; ветка `avm`, `CHAIN_AVM_SESSION.md`, `chain-avm`, `sync-avm`; не переспрашивать экономику — pure SHELL `currency_id=2`, PvP `commitResult`, no `credits`, no `npcSell`, no rewards; чинить `index.html`→`sync-avm`+AN Wallet→`wallet.send`; ничего не утверждать зелёным без факта».
