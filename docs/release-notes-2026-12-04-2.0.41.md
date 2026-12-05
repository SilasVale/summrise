# 2.0.41 发布记录（2026-12-04，最终事实）

本文件记录 2.0.41 的最终发布事实；每项均来自 API/本地实测或证据确认。发布源是
`origin/main` = **`67b7af8e9e3a8db19bf87d6ac4ef8d7ea0b34d86`**（annotated `v2.0.41` tag object
`9793dcf6726938f6d48507f82c4fc8395b0f9a49` → `67b7af8e`）。失败/阻断历史均保留；本版是
v2.0.38/2.0.39 失败与 v2.0.40 受管包操作恢复之后的新 cycle，未重写任何 tag 或历史。
本版 §4 中 deferred to 2.0.42 的 pack-delivery-on-update 项已在 2.0.42 有效重测并 **FAIL**，
后续修复面向 2.0.43；见 [2.0.42 发布记录](release-notes-2026-12-05-2.0.42.md)。

## 1. 发布事实（实测）

| 项目 | 最终值 |
|---|---|
| source / tag | `main` `67b7af8e9e3a8db19bf87d6ac4ef8d7ea0b34d86`；annotated `v2.0.41` tag object `9793dcf6726938f6d48507f82c4fc8395b0f9a49`，peeled `67b7af8e`。tag 直推超时、relay 就绪检查超时且未建 ref，最终经已存活的 relay SOCKS 隧道推送成功（无重复 push） |
| CI | ci.yml run `47350024488` attempt 1 `completed/success`，head_sha `67b7af8e` |
| installer | installer.yml run `47361050073` attempt 1 success（ref `v2.0.41`）；step 13 `prepare browser pack` success（CfT 158.0.8120.0，zip `1bdd1b02…` / 129,166,143 B）；step 20 `actual setup bytes: 187155844` success；step 21 authority gate success |
| draft / 发布 | GitHub release `469346734`，**16/16 assets uploaded**；经 finalize 恢复链后 `publish.json` `draft=false` |
| finalize | `release-2.0.41-finalize.md` 显式 `state: PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`，`pointer_last=true`；最终成功证据 `evidence-2.0.41/release-final-9_04erla/` |
| finalize config | `finalize-config-2.0.41.json` sha256 `ecaa7660fcc69dc3ec19761a00233149235a6dc706683595c52a306655e01486`（`--check-mapping` 通过） |
| 公共指针 | HTTP 200、**605 B**，version `2.0.41`，raw sha256 **`3cc8539f39852b69f3269ba97fc580f436776afa33417f3fb7b650bba08dd146`**，doc sha256 `d99d9f5f536d76e5be9d37327f4e42b9fc078e15c9bcc28080e7cd07823161ca`，issuedAtMs `1796398024328`；上一版 `5e09d2a0…2951`（2.0.40）经 finalize CAS 推进，未手改；两次 GET 字节一致 |
| 16 leaves | `/installers/releases/v2.0.41/canary/` 16/16 HTTP 200，尺寸与 sha256 全匹配（`SHA256SUMS` 1,405 B；`READY` 65 B = `sha256(SHA256SUMS)` = `8e33629c…`） |
| 关键资产 | setup `604708fa06439d690d6e26cc44b30adae80a127f86ce4658322c8e12296b7f0d` / **187,155,844 B**；device exe `d99d9f5f536d76e5be9d37327f4e42b9fc078e15c9bcc28080e7cd07823161ca` / 26,013,184 B；console exe `a05c9e19e10629376e167afe4c175f11ab46033d704b701472018229f1fab3fe` / 8,624,128 B |
| 部署 | console + 两机均 2.0.41（previous 2.0.40）；发布后验证 **5 PASS / 0 FAIL / 1 UNVERIFIED**（pack-delivery-on-update 未真机证明）。详见 §4 |

## 2. tag 树内实际交付（v2.0.41 / `67b7af8e` 已核实）

- **browse P1**：Rust CDP broker + 安全修复（脱敏、session 归属、URL/host allowlist、下载/剪贴板拒绝、截图上限、Unix cgroup fail-closed）、limits 与 adapter（capability 契约、close-on-end、`off` 路径字节不变）；默认 `SUMMRISE_BROWSE_BROKER=off`，分阶段 rollout。
- **update 交付 managed browser pack（方案 B）**：`0241fc23` 让版本更新本身携带并安装受管 headless-shell pack（`67b7af8e` 为配套离线 CLI 路径修复）。**注意**：修复已合入 tag 树，但真机交付路径在本次验证中 UNVERIFIED（见 §4）。
- **panel 390 / 菜单修复**：390 单条 app bar、CTA 无遮挡、关闭态菜单链接不再产生幽灵命中盒；a11y 基线去 pin；browser-acceptance 390 语义导航恢复。
- **a11y gates**：unit 25/25；rendered light/dark CI 步骤以语义选择器识别实时 CTA（不再依赖字体宽度），fail-closed。
- **finalize authority precheck**：`precheck_authority` 在下载任何资产前比对 main/tag/source/draft-target 四元组。
- **Forward B1/B2**：B1 设备契约/事件/allowlist；B2 的 `health`/`restarts`/`last_probe_ms`/`blocked_reason` 字段与 console 可见性、已重建 dist。
- **console dist**：committed page 与源逐字节一致（`build-web.sh --check`）。

## 3. finalize 恢复链（完整如实；均经 Lead 授权，无门禁绕过）

1. 前置已核：main frozen `67b7af8e`；CI `47350024488` a1 与 installer `47361050073` a1 success；tag peel、draft `469346734` target_commitish 同为 `67b7af8e`，16/16；`release-0273` worktree 复位到 tag，finalizer 具 512 MiB cap、copy-2 signer pin 与 authority precheck；证据目录 0700；config sha `ecaa7660…`，HOLD smoke 16 资产 PASS，HOLD 返回 `executed=false`；一次 `--phase draft` → `DRAFT_VERIFIED`。
2. **adapter `DESTINATION_EXISTS`**：冻结的 staged adapter 在目标版本目录已存在时无条件 Refuse，故不能在残留 staging 上直接重试。
3. **wrapper `TypeError: 'str' object is not callable`**：执行器自己的传输包装把 3 个 `run.__defaults__` 值打到 finalizer 新的 4 参数签名上——这是执行器缺陷，**不是信任/authority/state 门禁**；release 仍为 draft，指针未变（证据 `release-final-z6q7nue4`）。
4. 核验 16 个 staged 文件逐字节一致后，将残留目录**移动而非删除**到 `/var/lib/summrise/releases/.failed-2.0.41-canary-20261204T161420Z`（`staged-2.0.41-recovery-rename.json`）。
5. 按参数名对齐 4 个默认值（`inspect.signature` 复核）后**一次** corrected invoke：重新 staging、校验 bundle、**发布 release**（`publish.json` draft=false，published_at 16:24:14Z），随后公共资产下载遭遇 `curl rc=28`（IPv6 connect stall / `Failed to connect to github.com:443`）Refusal；指针仍 2.0.40，第二份 staging 目录保留为 `.failed-2.0.41-canary-20261204T171729Z`（证据 `release-final-rkjjmt5z`）。
6. **只读 no-resume 判定**：tagged finalizer 在 `run()` 第 360 行无条件 `validate_authority(..., draft=True)`，第 123 行要求 `release.draft is True`；已发布的 release 无法原地续跑，`--skip-authority-precheck` 也不绕过该行，且后续会发出重复 publish PATCH，故不再 invoke。
7. **Lead 授权的 re-draft recovery**：`PATCH release 469346734 {"draft":true}`（只改 draft 位）；复核 draft=true、16 资产 id/size/digest 未变、authority 四元组仍有效（`redraft-469346734.json`、`authority-verify-2.0.41-redraft.json`）。
8. 当前 16 文件 staged 哈希核验后原子移开到 `.failed-2.0.41-canary-20261204T171729Z`（两份 labeled backup 均保留）；传输层仅做 IPv4、有限重试、HTTP/1.1 与 `TransportRefusal` 映射（finalizer 已记录的 web→API fallback），校验/authority 逻辑未动；wrapper 4 默认值再次复核。
9. 最终 **一次** clean finalize → `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`、`pointer_last=true`（`release-final-9_04erla`）；`publish.json` `{"draft":false,"id":469346734}`；`pointer-promote.json` promoted，`2.0.40 → 2.0.41`，sha `3cc8539f…046146`；公共资产 15 web + 1 API fallback，无 Refusal。

全程无手改指针/产物/锁、无删除 staging、无第二次 finalize 绕过门禁；两份 labeled staging backup 保留为审计证据。`release-2.0.41-finalize-BLOCKED.md` 是完整恢复编年史，不是最终判据。

## 4. 部署与发布后验证

| 目标 | 结果 | 关键实测 |
|---|---|---|
| console 9VH92BJ | **DEPLOYED & VERIFIED** | 17:48:09–17:48:22Z 单次 swap（`swap241.log`）：live `a05c9e19…` / 8,624,128 B，`POSTHEALTH version=2.0.41`、`META41=True`；备份 `.bak-2.0.40` sha `170a60f9…`；公网 `/installer` 返回 `SummriseSetup-2.0.41-canary.exe` / `604708fa…` / 187,155,844 B |
| 设备 9VH92BJ | **2.0.41，pack 路径 PASS** | pid 49524，health ok/2.0.41，`current.txt=2.0.41`、`previous.txt=2.0.40`、`rolledBack=[]`；受管 pack `b61a280f…` / 224,965,632 B / 158.0.8120.0 与升级前逐字节一致（**sha 命中未重下载**）；`browser_pack_missing=0`、`ChromeNotFound=0` |
| 设备 84T3LIN | **2.0.41；pack-delivery-on-update 测试无效 ⇒ UNVERIFIED** | pid 19352，health ok/2.0.41，current/previous 2.0.41/2.0.40；但设备在任何人工干预前已自动升级（17:48:34Z），17:50:10Z 才移走 pack，随后 `sc stop`+重启只产生 `update.check from=2.0.41 to=2.0.41`，**未触发版本化 pack 交付**；18:05 按失败路径原子恢复旧 pack 并复核 L1 |
| 84T bridge / CPH4KB2 | 只读 PASS / 预期离线 | bridge：7738 listen pid 17436、nginx 5568/20848、反向 7736 pid 17192、任务 LastTaskResult=0、`GET / → 200`；CPH4KB2 20d 未连接，未连接/未升级 |

**发布后最终判据：5 PASS / 0 FAIL / 1 UNVERIFIED**（`post-release-2.0.41-executed.md`）：
item 1 指针；item 2 16 leaves + READY 链；item 3 tag object/peel；item 5 console；item 6 CPH4KB2 离线 + bridge 只读均 **PASS**；
item 4 的 pack-delivery-on-update **UNVERIFIED，deferred to 2.0.42**，既不得写 PASS，也不得写“修复失效”。

**L1 偏差（诚实记录）**：本会话 MCP `browser.open` / `browser.eval` 工具名不可解析（`unknown tool`），故两机 L1 改用受管 exe 的真实 `--version` + `--headless --dump-dom` 回显 `browser-pack-2.0.41-OK` / `-OK-84T`（`L1_OK=True`）；不声称 MCP browser 工具通过。

## 5. 已知限制

- **pack-delivery-on-update 未被真机证明**：84T 测试时序无效（自动升级早于移走 pack、同版本 restart 不触发交付，旧 pack 已恢复），item 4 = UNVERIFIED，**deferred to 2.0.42**；绝不写 PASS，也不宣称修复失效。9VH 的 sha 命中/不重下载是另一条路径的 PASS，不能替代交付测试。
- **M0（T1–T6）**：已合入 main `d655c3118a57544a1a126ed493c0f7c4ff10ed29`（当时 ci run `47389878852` attempt 1 为 RED），其后由 `b107b8b3836f8e37815739fd99b27609382ec101` 修复 CI，ci run `47398411739` attempt 1 **success——现已 genuinely green**。M0 晚于 v2.0.41 tag，**不在本版二进制内**，不追记为 2.0.41 交付。
- CPH4KB2 离线（20d），未连接、未升级。
- browse P1 默认 `SUMMRISE_BROWSE_BROKER=off`，需按 `off → shadow → on` 分阶段 rollout；已发布构建的 `/api/health` 没有 `browse` 块。
- 失败历史：v2.0.38（128 MiB cap）、v2.0.39（旧 signer + stale authority）、v2.0.40（受管包须人工恢复）记录均保留；失败 tag 未重写。

## 6. 回滚边界

设备 forward-only（versioned install 保留 `current`/`previous`，无降级）；console 保留 `.bak-*` 与旧 setup；公共指针仅经 finalize CAS，禁止手改产物/指针/锁，任何 Refusal 即停、不重试；GitHub tag/release 不可撤回，新 cycle 用新 tag；browse flag 分阶段回退只需调回 `shadow`/`off`。

## 7. 证据索引（均在 `.superpowers/sdd/round36-release/`）

`release-2.0.41-finalize.md`（显式 state）· `release-2.0.41-finalize-BLOCKED.md`（完整恢复编年史）· `ledger-2.0.41-release.md` · `docs-2.0.41-release.md` · `finalize-config-2.0.41.json` + `.sha256` · `hold-smoke-2.0.41.stdout` · `execute-{draft,finalize-2.0.41,finalize-2.0.41-corrected,finalize-2.0.41-ruling4}.log` · `evidence-2.0.41/release-final-{k0b76rxv,z6q7nue4,rkjjmt5z,9_04erla}/` · `public-verify-2.0.41.{json,stdout}` · `redraft-469346734.json` · `authority-verify-2.0.41-redraft.json` · `staged-2.0.41-{inventory-before-recovery.json,recovery-rename.json,recovery-rename2.json}` · `finalize-wrapper-signature-2.0.41-*.json` · `release-2.0.41-tag-installer-draft.md` · `installer-2.0.41.{run,jobs,steps,draft}.json` + `.job.log` · `tag-2.0.41-{create-push,push-tunnel,verify}.log` · `draft-2.0.41-*` · `deploy-2.0.41-executed.md` · `post-release-2.0.41-executed.md` · `postrelease-2.0.41.{pointer,leaves,sums,console,httpverify,tag}.json` · `integrate-m0.md` · `m0-t{1,2,3,4,5,6}-*.md`（M0，in progress）· `docs/release-notes-2026-12-04-2.0.40.md`。
