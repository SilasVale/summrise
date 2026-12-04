# 2.0.39 发布状态：**NOT PUBLISHED — HOLD / BLOCKED**（2026-12-04）

> **后续（2026-12-04T10:00Z）：2.0.40 已真实发布并经 finalize 验证，见
> [2.0.40 发布记录](release-notes-2026-12-04-2.0.40.md)。** 原 2.0.39 tag 与新失败 draft 均保留，
> 未重写历史；本文件继续作为 2.0.39 阻断期的 truthful 记录。

> 这不是 2.0.39 的发布成功记录。截至 **2026-12-04T08:20Z**，2.0.39 **未 finalize、未 publish、
> 公共 canary 指针仍为 2.0.37**。本文件只记录已实测的事实；任何 2.0.39 的 finalize state、
> 公共指针 sha、16 leaves 与设备/console 升级结果都**不存在**，不推断、不填写。
> 成功后应由发布记录任务改写为正式 release notes，并保留本文件为阻断期记录。

## 1. 已完成的发布前置事实（实测）

| 项目 | 已核实值 |
|---|---|
| source / tag | `main` **`27cb4839482e95fbf0606d45ac637c3b61a0aaab`**；annotated `v2.0.39` tag object **`33408c6e48c440fd7f69541db7be1789b89a8f33`** → `27cb4839`（push 经 relay 回退，API 复核） |
| CI | ci.yml run **`47281606367`** attempt 1，`completed/success`，head_sha `27cb4839`（5/5 jobs，a11y 门禁通过） |
| installer | installer.yml run **`47284335581`** attempt 1，`completed/success`；`prepare browser pack`、`stage and verify every final release byte`、`verify the complete draft authority…` 三步均 success |
| draft | GitHub release **`468805648`**，`draft=true`，**16/16 assets uploaded**；inventory `schema=1, version=2.0.39, channel=canary, sourceSha=27cb4839`，sha256 `10067e68df595b93b8a651385fc698a949884b8507079684213d5a8d9533e253` |
| setup | `SummriseSetup-2.0.39-canary.exe` **186,837,260 B**（≈186.9 MB），sha256 **`55ffe973bdffbf6c35b106f47b7052c702305381fbfb448f74b94843f86024c3`**；首次携带 headless-shell pack（158.0.8120.0，zip sha256 `1bdd1b02…`，exe 224,965,632 B） |
| 其他关键资产 | device exe `c73f07d7e7c991cfa021cef1b40b10ad4a121a44cad4b23a5555aad50b8deb8b`（24,777,728 B）；console exe `bf22ece14c7c340ec33b9bd1c2ee321f8771f4ac497336e9ba6c59b80c8f2f9b`（8,624,128 B）；`SHA256SUMS` 1,405 B sha `8078a616…`；`READY` 65 B sha `a4c2d1f6…` |
| 公共指针（手动 GET 复核） | 仍为 **2.0.37**，605 B，doc sha256 `7889a5e99f3a3db7cf486fbaae7c2031c891b8dfcb6b46a3b3e557a9d99eb958`，raw bytes sha256 **`bf37d515fbb9aff80860852f3b2bedd3eaebf55123620b563bf8ab558aa63533`**，`issuedAtMs=1796335982845`（08:20Z 两次 GET 一致） |
| finalize / 部署 | canonical `release-2.0.39-finalize.md` **不存在**；`deploy-2.0.39-executed.md` **不存在** → 设备与 console 升级 **PENDING**，不宣称任何机器已到 2.0.39 |

## 2. 阻断原因（HOLD smoke REFUSAL，未进入任何 execute 阶段）

- finalize 前置已就绪：config `finalize-config-2.0.39.json` sha256 `be1c457bd0cadce6e30224aa2cec7baecc795fce851dfc6845cb399f0c31df55`（`--check-mapping` 四检通过），证据目录 0700，`pointer_previous` 最后 GET = `bf37d515…`（2.0.37，605 B）。
- HOLD smoke 下载并校验了 16 个资产、SHA256SUMS、READY、inventory 与 sidecar 签名链；setup 实测 sha `55ffe973…` 同时等于 GitHub asset digest、`inventory.files` 与 `SHA256SUMS`，**不是下载损坏**。
- 受信签名链校验 **REFUSED**：冻结的 trusted signer `c9d5a844…`（3,019,024 B）仍强制 `expected 1..=134217728`（128 MiB），无法验证 186,837,260 B 的 setup。该 pin 早于合入 `27cb4839` 的 512 MiB 上限修复；CI 中用新构建的 512 MiB-capable CLI 验证通过，说明 draft 本身有效。
- 按「任何 Refusal 不重试」：**未运行 `--execute --phase draft`，未运行 `--execute --phase finalize`**，未 publish、未手改指针/锁、未升级设备或 console。
- 次级问题（仅记录为 follow-up，未改动 finalize 证据）：`hold-smoke` 脚本把 `inventory.files` 的值当作 hex 字符串比较，实际为 `{bytes, sha256}` 对象，导致 `inventory.files sha differs` 的误报；属脚本解析缺陷，不影响上面的 signer 结论。

## 3. 失败的 2.0.38 尝试（保留供上下文）

annotated tag `v2.0.38`（object `2bb8163a39780b46f23876e4cf2c86ba0a071ec0` → `ad94e78bed0fcfd1bfe64e7ac538106cdd288134`）**保留、未重写、未删除**。其 installer run `47270893396` 在 step 20 因同一 128 MiB 上限失败（setup 186,867,464 B > 134,217,728 B），无 16 资产 draft、无 finalize、未移动指针；canonical `release-2.0.38-finalize.md` 同样保持不存在。512 MiB 修复随 2.0.39 的代码落地，但**发布因受信 signer 未同步而再次停住**。

## 4. 解除条件（尚未发生）

1. 用已标记的 `27cb4839` 源码树重建并**经评审 pin** 一个支持 512 MiB 的 trusted signer（新的 `TRUSTED_CLI_SHA`/bytes 与 config signer pin），不得直接替换未评审的二进制。
2. 重新生成 config（含 config sha256），从头重跑 HOLD smoke；通过后各执行一次 `--phase draft` 与 `--phase finalize`，任何 Refusal 即停。
3. 复核公共指针 `version=2.0.39` / 605 B / sha 与 16 leaves 200、关键 sha；再做两台设备与 console 升级、managed-pack 验证。
4. 只有在出现真实 `state: PUBLISHED_DELIVERED_AND_POINTER_VERIFIED` 的 `release-2.0.39-finalize.md` 后，才把本状态记录改写为正式 release notes。

## 5. 明确未知 / 未执行

finalize state、2.0.39 公共指针 sha 与 issuedAtMs、16 个公共 leaves、设备/console 的 2.0.39 升级与 managed-pack 结果：**均无证据，标为 PENDING/NOT RUN**。CPH4KB2 仍预期离线（2.0.0，约 19 天未连接），未连接、未升级。

## 6. 证据索引（均在 `.superpowers/sdd/round36-release/`）

`release-2.0.39-finalize-BLOCKED.md`（阻断报告）· `ledger-2.0.39-release.md` · `finalize-config-2.0.39.json` + `.sha256` · `hold-smoke-assets-2.0.39.stdout` · `evidence-2.0.39/hold-smoke-2.0.39/helper-verify.stderr` · `.poll-installer-2039.state.json` + `.poll-installer-2039.log` · `release-2.0.39-tag-installer-draft.md` · `.poll-main-ci-2039.state.json` · `postrelease-2.0.39.poll.log` · `tag-2.0.39-create.log` / `tag-2.0.39-push-relay.log` · `draft-2.0.39-{inventory.json,SHA256SUMS,READY}` · `docs/release-notes-2026-12-04-2.0.38-failed.md`（失败先例）。
