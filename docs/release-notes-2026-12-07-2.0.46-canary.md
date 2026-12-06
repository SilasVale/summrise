# 2.0.46 canary 发布说明（2026-12-07）

> 状态：**PUBLISHED / 已发布（canary / pre-release）**。本文由 docs lane 依草稿写成；所有只有发布动作才能产生的值均已按 tag / installer / draft / finalize / verify / deploy 的发布实况逐项填实（原占位符清单见文末），渠道 channel `canary`。渠道 channel `canary`。草稿 `E/release-notes-2.0.46-draft.md`、计划 `E/release-2.0.46-plan.md`；`E/` = `.superpowers/sdd/round36-release/`（本地草稿证据，不属于发布文档树）。总索引见 [RELEASE.md](RELEASE.md)；本文是发布说明，不是计划。
> 冻结源 `80a132e7a65e05514b9e91178225d050c9b0e825`；annotated `v2.0.46` tag 对象 `78318c294b053a72d282b1d0b609ad742acdced8`（peeled = source，签名以 tag 实况为准）；公共 canary 指针 sha256 `ec18e86c65dd9974708178f2b9c1452e26a935f6ac2e22a4720760610c01f00a` / 字节 `605`；CI `47608392074`、installer `47609590880`、draft `470915976`、finalize `E/evidence-2.0.46/release-final-3x50t2wp/ (one HOLD/draft/finalize CAS, pointer-promote.json sha ec18e86c…00a, second-attempt refusal pointer_unchanged=true)`。

## 头条：恢复间隔披露 / Headline: recovery-gap disclosure

本版把 C6 recovery gap 从「console 无配对即无痕迹」改为可披露：设备在断链后第一帧携带自己实测的顶层 `channel_gap_ms`（`E/c6-taskbook.md:16-20`）；控制台据此在读取时派生 `last_outage={away_ms,back_at_ms,source}` 并加到 `/fleet` 与 `/fleet/:id`，优先级 console 配对 > device 实测 > journal，不估算、不改 audit 行（`E/c6-taskbook.md:22-26`, `E/c6-l2-review.md:11-13`）；Web 用既有 `.recovery-line` 渲染 `back after N` 并附 `data-recovery-source` 标明来源（`E/c6-taskbook.md:28-32`, `E/c6-l3-review.md:17-20`）。这是本版唯一一处用户可见文案变化。

English: the device's own measured gap now reaches the fleet when the console never wrote the `device.left` that pairs a rejoin. The first frame after a measured loss carries a top-level optional `channel_gap_ms`; the console derives `last_outage={away_ms,back_at_ms,source}` at read time on `/fleet` and `/fleet/:id` with precedence console pair > device measurement > journal, with no estimate and no `audit.jsonl` change. The web renders one honest `back after N` line with `data-recovery-source` attribution (`E/c6-taskbook.md:7-10`).

## What changed / 变更内容

- Device producer: 顶层可选 `channel_gap_ms`（`u64`, ms）只在重连后首帧出现一次，普通帧无此键；零值/无断链省略，无新依赖、无 audit 写入（`E/c6-taskbook.md:16-20`, `E/c6-l1-review.md:10-15`）。
- Console derive/API: `outages_from` 从 device gap 派生 `Absence {away_ms, back_at_ms, source:"device"}`，每 join generation 只接受一次；`last_outage` 三键形状不变、无 source 时省略，audit 行、`devices.json`、endpoint/schema 均不变（`E/c6-l2-review.md:11-18`）。
- Web disclosure: `back after 41 m` + exact-ISO `title` + `data-recovery-source="device"`；5 分钟下限、console 重启句优先、2 分钟/负/null/>30 天不渲染（`E/c6-taskbook.md:28-32`, `E/c6-l3-review.md:17-20`）。
- Test proof only, no product change: `test/browser-pack-missing` 用 RED→GREEN 钉住 503 `{"error":{"code":"browser_pack_missing",…}}`，commit `1478dee1`；Windows 分隔符失败已由后续 `a22fe48a`（separator-portable）修复，PR #117 已在 CI 通过后合并到 main `4fb2bf9d`（`76200376`←`a22fe48a`），合并后 CI 结果 `5/5 check-runs success at merge 4fb2bf9da27adf8b3b78158fd628590e1f906e27`（`E/browser-pack-missing-proof.md:1,31-33`, `E/pr-pack-missing.md:3-13`, `E/release-2.0.46-plan.md:10`）。
- No S5/visual change except the one honest recovery line: `<style>`/`<script>`/`<img>` 与基线逐字节一致，20px 卡片/白底/暗色模式未动；brand/logo 未触碰（`E/c6-l3-review.md:22-33,44`）。

## Verification / 验收（发布后由 release lane 填实数）

Expected `VERSIONINFO 2.0.46.0` on all five released EXEs（2.0.45 checker 为 4/4；setup 是否打戳由发布 lane 确认；根常驻 EXE 与 `SummriseDesktop.exe` 不属发布资产，`release-notes-2026-12-06-2.0.45-canary.md:17-26`）：

| exe | expected FileVersion/ProductVersion | observed |
|---|---|---|
| `SummriseSetup-2.0.46-canary.exe` | `2.0.46.0` | `PASS (raw checker): fixed FileVersion/ProductVersion=2.0.46.0; StringFileInfo strings=(2.0.46, 2.0.46); strict --expect 4-part string mode reports mismatch — no 2.0.46.0 string literal in setup` |
| `summrise-launch-2.0.46-canary.exe` | `2.0.46.0` | `PASS 2.0.46.0/2.0.46.0` |
| `summrise-device-2.0.46-canary.exe` | `2.0.46.0` | `PASS 2.0.46.0/2.0.46.0` |
| `summrise-console-2.0.46-canary.exe` | `2.0.46.0` | `PASS 2.0.46.0/2.0.46.0` |
| `summrise-shell-2.0.46-canary.exe` | `2.0.46.0` | `PASS 2.0.46.0/2.0.46.0` |

- Wire §(a)–(e) per device（9VH92BJ, 84T3LIN）：§(a)–(d) 同 2.0.45；**§(e) 新增 C6**：首帧 `channel_gap_ms` 在 1..=30 d 且普通帧无该键、`/fleet` + `/fleet/:id` `last_outage` 缺省或恰为 `{away_ms,back_at_ms,source∈{console,device}}`（线上 `back_at_ms` 是 u64 Unix epoch-ms 数字，ISO 仅出现在 Web 渲染的 `title`；`E/c6-contract-clarify.md`）、fixture-fed 41 m → `back after 41 m` + `data-recovery-source="device"`（1280 与 390）。9VH92BJ 结果 `PASS §(a)–(e) E1–E5 (run-1796537094955-10); live witness source=device away_ms=1066 back_at_ms=1796536605118 induced by console swap; file wire-evidence-2.0.46-9VH92BJ.md`；84T3LIN 结果 `PASS §(a)–(e) E1–E5 (run-1796537029221-12); live witness source=device away_ms=1145 back_at_ms=1796536605206 induced by console swap; file wire-evidence-2.0.46-84T3LIN.md`；窗口内无自然 gap 就标 fixture-fed，不谎称 live witness（`E/release-2.0.46-plan.md:30`, `E/c6-taskbook.md:34-38`）。
- `verify-release --version 2.0.46` 期望 **41 PASS / 0 FAIL**（manifest 固定，C6 不新增 verifier 行）；实际计数 `41 PASS / 0 FAIL`、verdict `PASS`（`E/release-2.0.46-plan.md:31`）。
- Console 9VH 单次 swap 2.0.45→2.0.46（建 `.bak-2.0.45`），升级证据 `9VH single swap 2.0.45→2.0.46, .bak-2.0.45 created, leaf 9373765b…533a19a/9,228,800 B, loopback+public /health 2.0.46, page meta 2.0.46, 2.0.45 residual 0 (C:\SummriseConsole\swap-2.0.46.log)`；device 前向升级 2.0.45→2.0.46，每机一次 `sc.exe stop SummriseLaunch`、从不 `sc start`，证据 `one sc.exe stop per device; 9VH pid 63152 @05:46:17Z, 84T pid 18612 @05:47:18Z; exactly 1 update.applied→2.0.46 each, rolledBack=0 (E/release-2.0.46-phase2.md:24-37)`；CPH4KB2 状态 `offline/unupgraded, fleet version 2.0.0, not part of this release`（`E/release-2.0.46-plan.md:29,44`）。
- **84T live pack-move + `browser_pack_missing` ApiError 演练是独立 ops 验证，不是发布 gate**：单独排期 ≤30 min，owner `device-upgrade-84t`、Lead GO；仅在其真实执行时才写入本说明的原始 JSON `not run (standalone ops window; Lead GO required)`（`E/release-2.0.46-plan.md:34-35`）。

## Known limitations / 已知限制与说明

- 84T（及 9VH）`browse.mode=off`：live pack-move 无法产出 `browser_pack_missing`，精确 code 计数 0；演练不是被假定 N/A，而是延期到独立窗口（`E/release-2.0.45-phase3.md:46`, `E/browser-pack-missing-proof.md:4,33`）。
- Host-Chrome 验收 flake（390px `ops-app-bar-current` 标记晚一帧）已由 `c5623857` 修复：有界 CDP 等待，未削弱断言，CI 为准（`E/browser-acceptance-flake-report.md:4-18`, `E/release-2.0.46-plan.md:23`）。
- `runs_exit.rs:863 "the refusal leaves no marker process"` 为既有 pre-existing flake：仅该测试 failed jobs **rerun once** 并记录；其他失败 = NO-GO（`E/release-2.0.46-plan.md:23,49`, `E/pr-crl.md:52`）。
- `verify-release.sh` P2 命名不匹配：期望通用 `release-canary.json` 而实际为版本化资产，rc=1；Python verifier 为准（`E/release-2.0.45-phase3.md:34`, `release-notes-2026-12-06-2.0.45-canary.md:38`）。
- C6 覆盖分析列出的两项 integration blocker（L1 生产侧 spend-once 测试、L4 fixture wire→/fleet→DOM 跨层腿）须在 tag 前由 integration lane 关闭；本说明不声称它们已通过（`E/c6-coverage-gap.md:48,52`）。

## Upgrade notes / 升级说明

- Console: 9VH 2.0.45→2.0.46 单次 swap，先确认 `.bak-2.0.45` 不存在再建，保留 `.bak-2.0.44`/`.bak-2.0.43`；loopback + public `/health` 与页面 meta 均为 2.0.46，2.0.45 残留计数 0（`E/release-2.0.46-plan.md:29`, `E/release-2.0.45-phase3.md:11-17`）。
- Devices: 仅前向 2.0.45→2.0.46；release lane 不做 pack move、不 `sc start`（`E/release-2.0.46-plan.md:44`）。
- Rollback: 指针回到 2.0.45 raw 605 B / sha256 `d9b1266b4f525a837b9fe51c84068a0b79201c4f2fabe0a22fc3143d4c14fa18`；console 由 `.bak-2.0.45` 经 `/end` + taskkill + `/run` 恢复（本版未用）（`E/release-2.0.46-plan.md:24`, `release-notes-2026-12-06-2.0.45-canary.md:3,36`）。

## Placeholder checklist — release lane 必填 / 待填清单

本文与 `docs/RELEASE.md` 的 2.0.46 小节共用下列字段；发布 lane 已按本清单逐项填实（原有 `TBD-RELEASE(<字段>)` 占位符全部消除，标注「条件」的演练项按未运行如实记录）。

| 字段（`<字段>`） | 出现位置 | 由哪一步填值 |
|---|---|---|
| `source-sha` | 本文状态 + RELEASE item | tag 后冻结的 `main` sha |
| `tag-sha` | 本文状态 + RELEASE item | annotated `v2.0.46` tag 对象 |
| `pointer-sha` / `pointer-bytes` | 本文状态 + RELEASE item（各 2 处） | promote 后 live-read 指针 |
| `ci-run-id` / `installer-run-id` | 本文状态 + RELEASE item（各 2 处） | final main CI / installer run |
| `draft-id` / `finalize-receipts` | 本文状态 + RELEASE item（各 2 处） | draft id / finalize CAS receipts |
| `pr117-ci` | 本文 What changed | PR #117 最终 CI 结果 |
| `vinfo-setup` / `vinfo-launch` / `vinfo-device` / `vinfo-console` / `vinfo-shell` | 本文 VERSIONINFO 表 5 行 | `--expect 2.0.46.0` checker 观测 |
| `wire-9vh` / `wire-84t` | 本文 Verification + RELEASE item（各 2 处） | 两机 wire §(a)–(e) 结果，fixture-fed/live 如实标注 |
| `verify-count` / `verify-verdict` | 本文 Verification + RELEASE item（各 2 处） | `verify-release --version 2.0.46` |
| `console-swap-evidence` / `device-upgrade-evidence` | 本文 Verification + RELEASE item（各 2 处） | swap/leaf sha、`.bak-2.0.45`、每机一次 stop 的 events |
| `cph-status` | 本文 Verification + RELEASE item（各 2 处） | CPH4KB2 在线/升级状态 |
| `drill-json`（条件） | 本文 Verification + RELEASE known limits（各 2 处） | 仅独立 84T ops 演练真实执行时填原始 JSON |
| `asset-01-bytes` … `asset-16-sha` | RELEASE asset 表 16 行 × bytes/sha = 32 格 | installer 16-asset live-read pins，空目录 restage |

资产 32 格逐项（均只在 RELEASE.md asset 表出现）：`asset-01-bytes` `asset-01-sha` `asset-02-bytes` `asset-02-sha` `asset-03-bytes` `asset-03-sha` `asset-04-bytes` `asset-04-sha` `asset-05-bytes` `asset-05-sha` `asset-06-bytes` `asset-06-sha` `asset-07-bytes` `asset-07-sha` `asset-08-bytes` `asset-08-sha` `asset-09-bytes` `asset-09-sha` `asset-10-bytes` `asset-10-sha` `asset-11-bytes` `asset-11-sha` `asset-12-bytes` `asset-12-sha` `asset-13-bytes` `asset-13-sha` `asset-14-bytes` `asset-14-sha` `asset-15-bytes` `asset-15-sha` `asset-16-bytes` `asset-16-sha`。

---
Sections: 6 `##` + title/status header | Source: `E/release-notes-2.0.46-draft.md` (content copied, draft not committed) | Placeholders: only release-produced values, all listed above.
