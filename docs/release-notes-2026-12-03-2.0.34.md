# 2.0.34 发布记录（2026-12-03）

## 1. 摘要
2.0.34 canary 于 2026-12-03 走完 update 审计事件实现/评审/整合 → tag → CI → installer → draft → finalize → 公共验证/设备/console 升级。
本版核心是结构化 update 生命周期事件与重启 run 的诚实处置：`events.jsonl` 新增 `update.check/applied/refused`（closed sets），
`restart` 前把未结束的 run 标为 `interrupted`，不伪造 exit / `runs.jsonl` 行；`State`/`Update` 单快照、`SCHEMA_VERSION=1` 不变。
基线为 2.0.33（前指针 `2b41e179…`），同版还含面板 AI activity 首屏修复与两处 CI 真实回归修复。

## 2. update 审计事件 / restart disposition：实现 / 评审 / 整合
- 实现（task-212/225）：`feat/update-audit` 上 `4440bfd2…`（实现）+ `99949c56…`（e2e 补测）。`store.rs` 定义 3 事件名 /
  4 outcome / 9 `reason_kind` 闭合集合与 8 键 envelope（`event, ts_ms, from, to, sha256, outcome, reason_kind, run_id`）；
  `run_id` 恒 null、digest 仅 64-hex 或 staged sidecar、自由文本不入行；只在 `record_update_check`、
  `apply_swap_result`（原 `at_ms` dedupe 之后）与成功 `record_version_change` 三处 emit；新增 `tail_update_events(prefix, limit)`，
  `/api/panel` 与 `state.get` 加 `updateEvents`，无新 MCP 工具。`ReasonKind` 未知/缺省码映射 `unspecified`（A2 修复）。
- restart：`runs.rs::close_open_pending()` 以 `ExitDisposition::Interrupted` 关闭 open run（无 exit code、无 `runs.jsonl`）；
  `restart.rs` 一次性 pre-exit slot 保证先关闭再 `exit(0)`，保留 2 秒答复延迟；readback 为 unknown，不伪造成功。
- 评审：`review-update-audit.md` 首轮 **REQUEST CHANGES**（B1：缺两条 e2e）→ 补测后 `review-update-audit-2.md` **APPROVE**
  （B1 关闭、A2 修复；A1 轮转锁 / A3 `usize::MAX` tail 为非阻断 follow-up）。
- 整合（task-214）：cherry-pick 到 main 得 `14e32fe7` + `103d5862139add7bdab1e509e2002247c164fe44`，9 文件全在 scope，
  `git diff --check` 干净；`update_audit` 7 / `reason_kind` 1 / `restart_disposition` 2 / `swap_ingest` 3 / `runs_exit` 6 /
  `summrise-launch` 168 全绿，fmt/clippy exit 0；CAS FF main + direct push，`ls-remote` 验证。完整 device suite 的 19 个
  Chrome 启动环境超时为既有失败，均不在改动文件中。
- 同版产品修复：面板 AI activity 首屏不可见（task-230/231/232）——50 行已 SSR，但列表被放在说明/counts 之后且处于 36rem
  内部滚动区、Chrome overlay 滚动条不可见；改为列表前置、"Newest 50 of N calls in this window."、空态仅 `counts.calls==0`、
  可见滚动条 + 底部渐隐，review APPROVE，main `020e2ff5…`。
- 发布前 CI 真实回归：`020e2ff5` 的 panel 文案测试与 `scripts/device-ui-browser.mjs` 正则未同步，以及 launcher 新写
  `reason_kind` 但 device `SwapResult` 仍 `deny_unknown_fields`（Windows lifecycle 60s 超时）；两条 lane 经 implement/review/
  integrate 后 main `90e57189…`，CI 才放行 tag（无 rerun）。

## 3. 发布事实（measured）
- 源码基线（tag peeled / 冻结 main）：`90e571896a657bb5d9aaa9a6450798518160920b`。
- tag `v2.0.34`：annotated 对象 `f7b35e251362df391701446ef208def96d01bd8e` → peeled `90e57189…`；direct push 成功（relay 未用），API 验证一致。
- CI `ci.yml` run `47031196052`：push/main，attempt 1 `completed/success`，5 jobs 全绿，0 rerun；installer `installer.yml`
  run `47032737953`：push/v2.0.34，attempt 1 success，0 rerun。
- draft `467250917`：16 资产全 `state=uploaded`（draft 阶段 `draft=true`/`prerelease=false`）；finalize 后 GitHub release
  `467250917` `draft=false`/`prerelease=true`/`published_at=2026-12-03T04:43:16Z`，16 assets。
- finalize：HOLD smoke exit 0 → 单次 `--execute --phase draft` `DRAFT_VERIFIED` → 单次 finalize
  `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`，`pointer_last=true`。仅一次参数格式 preflight 拒绝（`--config-sha256`
  误传 sidecar 路径，零副作用），无 substantive Refusal、无重试；prod pubkeys 验签通过。
- 指针 `https://console.saisi.online/installers/release-canary.json`：605 B，version 2.0.34，sha256
  `60b4c5c4e5b56f9a083d6491b3b9350ada3a2236e279ada657154e9311d43376`（自 `2b41e179…` 单向提升）；device exe 24,299,008 B
  sha `e05bd7a9a134d3197b5459ef16f4c93a9ecdd343faa68a472a0aa7613158f39b`。
- 16/16 leaves HEAD 200 且尺寸匹配（base `https://console.saisi.online/installers/releases/v2.0.34/canary/`，含 7 sidecar）；
  READY → SHA256SUMS → 资产、指针 → device exe 哈希链完整；无 2.0.33 活跃残留、0 5xx。
- `public-asset-source.json` 16 条：**9 `endpoint=api`**（pinned asset ids）+ 7 `endpoint=web`，redirect_hosts 均为
  `release-assets.githubusercontent.com`、redirects=1；web 下载失败未中止 finalize，size/sha 全匹配。

## 4. 设备 / console / installer staging
- DESKTOP-9VH92BJ 与 84T3LIN：device 2.0.33 → **2.0.34/canary**（官方 HTTPS 指针，各一次 `sc stop/start SummriseLaunch`），
  `current/previous` 2.0.34/2.0.33、`rolledBack: []`、`state.update applied/to 2.0.34`、baseline sha `e05bd7a9…`、服务 RUNNING；
  DESKTOP-CPH4KB2 离线 2.0.0 未触碰；公共 `/fleet` 两机 online/2.0.34。
- 9VH92BJ console：公共 exe sha `53bcf7da…86ed`（8,591,872 B）一次换入，旧 exe 备份 `.bak-2.0.33`，任务 Running，
  本地/公共 `/health`、页面 meta 与 `/fleet` 均 2.0.34。
- installer staging：`SummriseSetup-2.0.34-canary.exe`（93,440,554 B，sha `52a9c7d2…439ca`）stage 到
  `C:\SummriseConsole\installer\`，`/installer` 报 2.0.34，`/installer/download` HEAD 200。
- 独立未认证公共验证（`public-verify-2.0.34.md`）：pointer、16 leaves、哈希链、4 个 console 端点、GitHub release、fallback 证据
  全 PASS，29 请求 0 非 200 / 0 5xx。

## 5. 验证命令
```sh
git ls-remote origin refs/tags/v2.0.34                                   # f7b35e25… → 90e57189…
curl -sS https://console.saisi.online/installers/release-canary.json | sha256sum  # 60b4c5c4…43376
curl -sS https://console.saisi.online/health                             # "version":"2.0.34"
```

## 6. 证据
`.superpowers/sdd/round36-release/`: `taskbook-update-audit-current.md`、`implement-update-audit.md`、`review-update-audit.md`、
`implement-update-audit-e2e.md`、`review-update-audit-2.md`、`integrate-update-audit.md`、`execute-2.0.34.md`、
`finalize-2.0.34.md`、`public-verify-2.0.34.md`、`evidence-2.0.34/release-final-bjy3j3io/public-asset-source.json`。
