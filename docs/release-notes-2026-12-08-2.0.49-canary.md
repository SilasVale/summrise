# 2.0.49 canary 发布说明（2026-12-08）

> 状态：**PUBLISHED / 已发布（canary / pre-release）**。2.0.49 于 2026-12-08T20:28:49Z 作为 pre-release 发布；本文是 S10 的 tracked docs 记录（随 docs PR 合并公开，未作为 GitHub release body 发布）。本文由 docs lane 依 `E/round18/release-notes-2.0.49-draft.md` 与 `E/round18/release-2.0.49-record.md` 写成；只有发布动作才能产生的值按 tag / installer / draft / finalize / verify / deploy 的发布实况填实，渠道 channel `canary`。`E/` = `.superpowers/sdd/round36-release/`（本地草稿证据，不属于发布文档树）。总索引见 [RELEASE.md](RELEASE.md)；本文是发布说明，不是计划。
> 冻结源 `3db1b358644a4fb5739f99f256ce88527c3bad31`；annotated `v2.0.49` tag 对象 `c429149eb6f2bff07f3ec64fafcfaacabc772462`（peeled = source；未签名（tag 实况））；公共 canary 指针 sha256 `9d475bf543651b8417b9e59c15797452653bbb8f22739736375ef3663ddb7f27` / 字节 `605`；CI `48141414454`、installer `48145169773`、draft `474259758`、finalize `E/evidence-2.0.49/release-final-umw9t4xm/`。
> 2.0.49 是 2.0.48 的 re-cut：2.0.48 在 GO 阶段被阻断（tag 之后 main 继续前进，finalizer 的 authority tuple 过期；S3 指针阶段从未执行，无锁、指针未动），v2.0.48 tag 与 draft `473406270` 作为 superseded 保留、永不发布（`E/round18/r48-draft-2048-disposition.md`、`E/round18/ledger-round22.md:303`）。上一已发布指针是 2.0.47，所以 2.0.49 实际包含 2.0.48 波次与 2.0.49 波次合入的全部内容。

## What changed / 变更内容

### 架构波次（architecture wave）

Round 48 按 Lead 的 console/device 架构设计（本地 spec `2026-12-07-console-device-architecture-design.md`，未入库；见 `E/round18/ROUND-48-SUMMARY.md` §2）推进；B 迁移计划由 Lead **APPROVED**（`E/round18/arch-b-migration-plan.md`；门槛 ratified：UI 变更 ≤10 s 且无需重启、proxy switch 期间 0 计划外重启/5xx、p95 ≤ +10%、签名二进制部署 ≤5 min）。2.0.49 中合入的部分（均为 main 上的 squash/merge commit）：

- **P2 node view**：node view 由 identity/registry/panel port 派生（#249 `f808a4ba`）、node workspace binding 钉住（#248 `10ac9822`）、address book 钉地址而非 service/workspace 事实（#246 `e6843c67`）、每个 door 一次 policy pass/一条 call record（#247 `2ce7a322`）；`SUMMRISE_NODE=1` 下拒绝不是本节点的 console channel（#254 `eaf5c58f`）。
- **P3 control plane**：Enrollment v1 wire type + golden fixtures（inert，#259 `66636f4c`）、principal members/join codes/role revocation（#261 `f05fbd2d`，`SUMMRISE_P3_PRINCIPALS` gate，默认关闭）、join-codes 快照与新行 `v:1`（#262 `59aad86d`）、TokenScope v1 claims dual-read（#264 `2807b5be`）、ControlState v1 epoch pin 与设备吊销（#266 `2fab397f`）、签名 enrollment credential（#269 `6882ce80`）、PrincipalAssertion/HolderProof v1 wire types（inert，#271 `4520dce7`）、便携 principal assertion（#273 `3db1b358`，`SUMMRISE_C1_ASSERTIONS` 后）。
- **P4 resolve router**：Resolve v1 request/reply wire types（inert，#263 `8258b7b5`）、workspace-scoped resolve router seam（#268 `cf96b4b4`）、纯 resolve router 决策模块（#272 `e7207c7f`）。
- **Namespace / service authority**：ServiceUri/ServiceRef v1（#233 `0c41da8b`）、MCP door 接受 service URI scheme（#242 `86bee0d3`）、console page 解析 namespace（#250 `f507c8d9`）、`/health` 公布 `features.service_uri`（#253 `dd32387a`）、frame panel door 消费 service namespace（#265 `226e0a21`）。
- **Tenancy**：workspace isolation matrix G4 加固（#238 `d8638e87`）、session/token 上的 member/operator/admin role claims（#243 `b18da41f`）、按 workspace grant epoch 吊销过期 token/grant（#244 `79e2701b`）。
- **Mesh**：broker 拒绝绑定 local boundary 之外的地址（#257 `be050d1a`）。
- **A1/A2 代码**：A1 page-dir deploy 的 G1-G4 护栏（#228 `69cfabc0`）、A2 角色映射与 `http/page_host` 抽取（#235 `7d0cbb44`）。
- **设计/ADR（非代码）**：A3 namespace ADR、A5 evidence matrix、P2-P6 briefs（均在 `E/round18/` 本地证据中）。P5 RouteGrant v1（#278）在发布时仍开放，**不在 2.0.49**。

### 安全修复（security fixes）

- Plugin destructive-consent bypass 修复（#225 `d2812c24`），并修掉其遗留的 root `PluginTool::destructive()` 推导问题：`readOnlyHint` 永不降级 destructive（#234 `39461117`）。
- Console page-dir deploy 的 G1-G4 护栏（page 与 binary lockstep staging + hash、ACL 仅 SYSTEM/Administrators、atomic swap + rollback、planned deploy 记录）（#228 `69cfabc0`）；PowerShell ACL/swap 机制在真实 Windows 上仍 UNVERIFIED。
- Mesh broker bind guard（#257）；workspace grant epoch 吊销（#244）；workspace 隔离矩阵（#238）；对拒绝凭据按 route/source/credential fingerprint 归因（#241 `36461c89`）。
- 签名 enrollment credential（#269）与便携 principal assertion（#273，gate 默认关闭）。
- 依赖升级：russh 0.55→0.65（#224 `45a5b9d2`）、zip 8.6.0→9.9.0（#239 `a4effcfd`）、rusqlite 0.41（#267 `b3b5b06e`）。
- **未随本版发布**：broker TLS（仅设计，phase 2b）；P3/C1 新能力在默认关闭的 gate 后；O1 仍默认关闭。

### 依赖审计减少（audit reductions）

Device lockfile 的 `cargo audit`（cargo-audit 0.23.0，同一条 advisory DB）逐级下降，每一步 0 个新增 advisory ID：

| 步骤 | 结果（vulns / warnings） | 来源 |
|---|---|---|
| 基线（2.0.47 之后） | **27 / 12** | `E/round18/r48-cargo-audit-post-russh.md:8` |
| russh 0.65 (#224) | **14 / 11**：清除 7 个 russh/russh-cryptovec + 6 个传递 crypto advisory，新增 0 | `E/round18/r48-cargo-audit-post-russh.md:32-43` |
| zip 9.9.0 (#239) | **6 / 11**：8 个 zip advisory 全清（含 9.1 critical），新增 0 | `E/round18/r48-zip-upgrade.md:60-61,82-83` |
| rusqlite 0.41 (#267) | **5 / 11**：只移除 `RUSTSEC-2026-0459`，新增 0 | `E/round18/r48-libsqlite-upgrade.md:35-42` |

剩余 5 个 advisory（rmcp 2.2.0 ×2、url 2.5.8、cookie 0.18.2、curve25519-dalek 4.1.3）**未修**，见 Known limitations。

### 其他 notable 变更

- Console/panel a11y 与对比度：#240 `2daccc81`、#245 `90779b8e`、#252 `28d04f41`、#258 `9e2023ad`；#229 `6b3cc9de` 见证 CDP target readiness 并命名其 timeout（F05）。
- O1 live viewport Stage B0-B5：#157 `c924e85d`、#164 `fe964007`、#166 `ef6294b1`、#167 `a88bbad9`、#169 `8e871130`、#170 `ac8e2f46`、#171 `d3b855e4`；console-signed frames-only grant #156 `ba44dec8`；O1 ops polish #153 `95f9eb1d`；O1 S5 tokens #147 `aa352908`。O1 仍默认关闭，真实上游帧见证 UNVERIFIED（本机 Chrome CDP 从不回应）。
- Session list rev-delta merge #260 `09996615`；route docs #232、route-auth matrix #256；MIT metadata #230；flake hardening #236/#251/#255。

## C6 recovery-gap disclosure（沿用 2.0.46，未改动）

本版不改变 C6 行为。以下为 2.0.46 发布说明节选（省略证据引用与末句；完整原文见 `E/published-fetch/release-notes-2026-12-07-2.0.46-canary.md.published:8,10`）；其中“本版唯一一处用户可见文案变化”只对 2.0.46 成立：

> 本版把 C6 recovery gap 从「console 无配对即无痕迹」改为可披露：设备在断链后第一帧携带自己实测的顶层 `channel_gap_ms`；控制台据此在读取时派生 `last_outage={away_ms,back_at_ms,source}` 并加到 `/fleet` 与 `/fleet/:id`，优先级 console 配对 > device 实测 > journal，不估算、不改 audit 行；Web 用既有 `.recovery-line` 渲染 `back after N` 并附 `data-recovery-source` 标明来源。
>
> English: the device's own measured gap now reaches the fleet when the console never wrote the `device.left` that pairs a rejoin. The first frame after a measured loss carries a top-level optional `channel_gap_ms`; the console derives `last_outage={away_ms,back_at_ms,source}` at read time on `/fleet` and `/fleet/:id` with precedence console pair > device measurement > journal, with no estimate and no `audit.jsonl` change. The web renders one honest `back after N` line with `data-recovery-source` attribution.

2.0.49 的 wire §(e)/§(f) 结果：**UNVERIFIED** - G10 wire matrix 本波未执行（见 Verification）。

## Verification / 验收

门禁编号沿用 2.0.47 计划的 G0..G12b 门禁集（`E/round18/release-2.0.47-plan.md`），与 `E/round18/release-2.0.49-record.md` 和 2.0.49 草稿一致。observed 只写有证据的值；没有证据的格子写 UNVERIFIED 与原因，不用 2.0.47/2.0.48 的记录值顶替。

| gate | 2.0.49 observed |
|---|---|
| G0 发布前置只读 | **PASS** - 19:35:09Z FROZEN `3db1b358`（稳定 723 s、0 开放非草稿 PR）；relay 1081 LISTEN；tag 前本地/远端 `v2.0.49*` 为空 |
| G0.5 O1 集成本地门禁 | **UNVERIFIED** - 未跑；本波只执行 publish/finalize，无 2.0.49 专属本地门禁记录 |
| G0.6 最终 main CI | **PASS** - ci.yml run `48141414454` attempt 1 completed/success，**5/5** jobs（含 Windows lifecycle） |
| G0.7 指针锚点重取 | **PASS** - 605 B raw sha `f8bf1970…56293c`（2.0.47），20:09Z live 复测、20:27Z 再锚定，local == public |
| G1 冻结 + tag | **PASS** - annotated `v2.0.49` object `c429149e…` peeled `3db1b358…` == `$MAIN`，push 一次 |
| G2 CI + installer | **PASS** - installer run `48145169773` attempt 1 success 19:57:44Z；`AUTHORITY`/`READY` 断言齐全 |
| G3 Draft + 资产核对 | **PASS** - draft `474259758`，16 assets size/sha 匹配；`sha256sum -c SHA256SUMS` 14/14；`READY == sha256(SHA256SUMS)` |
| G4 config + HOLD | **PASS** - 0 TODO/0 TBD、json ok、authority tuple 唯一；HOLD `{"state":"HOLD","executed":false}` rc=0；sidecar `76bb5e25…f2e6fde` |
| G5 draft phase | **PASS** - 20:26Z 恰好一次 → `DRAFT_VERIFIED`、`published:false`；receipt `release-final-jefq2q1b` |
| G6 finalize phase | **PASS** - 20:27-20:29Z 恰好一次 → `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`、`pointer_last:true`；指针 `f8bf1970…` → `9d475bf5…`；receipt `release-final-umw9t4xm` |
| G7 公网验证器 | **PASS** - `scripts/verify-release.py --version 2.0.49` → **TOTAL 41 PASS / 0 FAIL，VERDICT=PASS，exit 0**（20:44-21:11Z；A 指针 9、B 资产 16/16 + 交叉 5、C git 6、D console 5） |
| G7b wrapper P2 自测 | **UNVERIFIED** - `verify-release.sh` 未运行（需要 mirror + device 目录 + 通用指针文件名） |
| G8 9VH console 单次 swap | **PASS** - 20:48:20Z 单次 swap，uptime 只重置一次后单调；loopback `100.74.250.98:7736` 与公网 `/health` 均 2.0.49、page meta 2.0.49、exe `07aadbca…c266f`、page dir `a5b4ac3b…47109`；rollback 未用 |
| G9 设备应用 | **PASS（outside window）** - 设备 update poll 自动应用：84T 20:37:36Z（pid 5748）、9VH 20:48:33Z（pid 63128），各一次 `update.applied` 2.0.47→2.0.49；`current/previous` = 2.0.49/2.0.47（两机）、`rolledBack=[]`、`phase=idle`、FileVersion 2.0.49.0；release lane 未 `sc start`、未手动安装 |
| G10 wire matrix §(a)-(f) | **UNVERIFIED** - 未跑（需 operator/S7 设备窗口）；除 FileVersion 2.0.49.0 外无 leg 证据，§(f) f-local 还需 operator 批准 |
| G11 文档 | **PARTIAL** - 本文与 [RELEASE.md](RELEASE.md) 的 2.0.49 条目由本 docs PR 提供，`RELEASE.md` 资产 pin 与 G3/S6 的 16/16 一致；notes page 200 未验证 |
| G12 soak（>=60 min，只读） | **PASS / SOAK-GREEN** - 5 轮连续绿，21:13:32Z-22:24:37Z 共 **71.08 min**；指针 605 B `9d475bf5…db7f27` 5 轮无漂移；9VH/84T online 2.0.49、`rolledBack []`、`phase idle`、无计划外重启；CPH4KB2 offline 2.0.0 排除 |
| G12b 证据包 | **PARTIAL（pack-v2）** - 打包机制 PASS：326 members、tar `b72c0ec36976…be09f`、`SHA256SUMS` 325 OK / 0 FAILED、结构 0 absolute/`..`、masking CLEAN；整体仍 **PACK-INCOMPLETE**（live S5、wire matrix、CPH4KB2、未发布 notes 等内容缺口）（`E/round18/r48-release-2049-pack-2.md:4-5,34-55`；release record 的 S9 行早于 pack-v2） |

- **VERSIONINFO**：两机 `versions\2.0.49\summrise-device.exe` 实测 **FileVersion/ProductVersion 2.0.49.0**（`E/round18/r48-device-autoupdate-watch.md` §5）。setup/console/launch/shell 的 4 段版本资源未逐项取证 → **UNVERIFIED**；根常驻 EXE 无版本资源是既有事实。
- **CPH4KB2**：offline **2.0.0**（last seen 2026-11-14T17:47:45Z），未触碰、未升级，不属于本版。

## Known limitations / 已知限制与说明

- **剩余 5 个 cargo-audit advisory 未修**：rmcp 2.2.0（`RUSTSEC-2026-0457`/`-0462`）、url 2.5.8、cookie 0.18.2、curve25519-dalek 4.1.3；另有 11 个 warning（unmaintained/unsound/yanked）。不得说成已修。
- **G0.5、G7b、G10 未跑，G11 notes page 未验证**；S5 live negative probe 也只有 sandbox 探针（指针/inventory/SHA256SUMS 篡改、缺资产、错误 sha、CAS 冲突均 rc=1 拒绝），真实二次 finalize 拒绝仍需 Lead GO/operator 窗口。
- **无自然 41 m 见证**：本波未取得自然 gap；不得宣称 live natural。
- **Windows runtime 未在 Linux host 上实测**：只做交叉编译；A1 的 PowerShell ACL/swap 机制在真实 Windows 上 UNVERIFIED。
- **Broker 控制面仍是明文**：mesh TLS 仅设计（phase 2b），未随 2.0.49 发布。
- **O1 默认关闭**：web ops 只在字面量 `local` 挂载；真实上游帧见证 UNVERIFIED（无浏览器驱动）。
- **P3/C1 新能力在默认关闭的 gate 后**：`SUMMRISE_P3_PRINCIPALS`、`SUMMRISE_C1_ASSERTIONS` 未默认开启；多个 wire type 是 inert 的。
- **CI flakes**：发布 CI attempt-1 5/5，未使用 rerun；flake registry F01-F18 仍是跟踪清单，本说明不声称 flake 已修。
- **CPH4KB2 离线 2.0.0**：不升级、不等待、不阻塞。
- **容量观察**：soak 中 `/audit/source` 每轮都距 8,388,608 B 上限 34-291 B；host disk 85%。属既有容量风险，由 audit-retention lane 负责。
- **Q3/Q5/Q9 operator 未决**：SSD 采购、PAT 轮换 + 重启窗口、DSH 重启窗口仍属 operator。
- **Landing live 部署仍阻塞**：Cloudflare token 无效（401），线上仍是旧构建；本地对比度修复已在 main。

## Upgrade notes / 升级说明

- **Console**：9VH 2.0.48→2.0.49 单次 swap（2026-12-08 20:48:20Z），page 与 binary lockstep（exe `07aadbca…c266f`、page `index.html a5b4ac3b…47109`），一次计划内重启后 uptime 单调；回滚目标保留：`summrise-console.exe.bak-2.0.48`（pre-deploy live 2.0.48，10,505,728 B，`3f6f37b5…cb3db`）、`page.bak-20261208T204820622Z`、`run-console.cmd.bak-pagedir-20261208`（`4085a8fe…65e6`）。
- **Devices**：两机由设备自身 update poll 自动更新 2.0.47→2.0.49（84T 20:37:36Z、9VH 20:48:33Z；非 S7 手动窗口）；`current/previous` = 2.0.49/2.0.47、`rolledBack=[]`、`phase=idle`、FileVersion 2.0.49.0；release lane 未 `sc start`、未手动安装。
- **Rollback**：指针 previous 为发布前 live 指针（2.0.47，**605 B** / sha256 `f8bf19708260c606b83d4af7a4b95398b78c3aa0cd2e0c219ab62ceb1f56293c`，20:09Z live 复测、20:27Z 再锚定）；promote 收据 `previous_sha256` 与之相符；console 用上述备份回滚（本版未用）；设备 forward-only，只能 fix-forward 或 revocations。
- **CPH4KB2**：离线 2.0.0，不升级。
