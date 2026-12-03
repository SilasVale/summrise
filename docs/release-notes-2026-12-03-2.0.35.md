# 2.0.35 发布记录（2026-12-03）

## 1. 摘要
2.0.35 canary 于 2026-12-03 完成 supervised forward 阶段 A 的实现/评审/修复/整合，随后走完 tag → CI → installer → draft → finalize → 公共验证 → 设备/console 升级。
源码基线 `dfe9b2b204e8297581220ef841b71e775238393f`（tag v2.0.35 peeled）；首次发布尝试因 4 个真实测试失败在 CI 前置停止（未 tag），修复后重试全绿并完成发布。
前指针 `60b4c5c4…`（2.0.34）单向提升到 2.0.35。tag 之后的 main `e231a0d3…` 为面板 UI 改动，属 2.0.36 内容，不在 v2.0.35 内。

## 2. supervised forward 阶段 A：实现 / 评审 / 修复 / 整合
- 实现（`a97b4302…`，base `da86ef4b…`）：`supervise` 全新增量配置，默认缺省即 legacy 规则字节不变；tcp/http 探测经隧道进行，interval 下限 5000 ms、timeout 上限 30 000 ms、backoff 1–4 项且每项 ≤15 000 ms、`max_restarts` 默认 3 上限 4；两次连续失败标记 `degraded`，按有界阶梯取消并重建执行器，预算耗尽留 `failed` 行；`log.max_bytes` 复用 64 MB 单代轮转。
- 仅 `origin:product` 行受监管：bridge.ps1/nginx/操作者自建隧道从不接管；无新 MCP 工具、无 state 字段、无任意命令执行，`BEFORE_EXIT` 仍只有一个 slot（stop-supervisors → close-runs → exit）。
- 评审 `review-supervised-forward-a.md` = **REQUEST CHANGES**（B1 取消/过期 supervisor 在 probe await 后污染新代状态与预算；B2 supervised product 行未强制 key-by-reference 与 `host_key` SHA256 pin）；修复 `7d1e718f…` 加 generation/epoch guard 与安全边界、legacy 不变；复审 `review-supervised-forward-a-2.md` = **APPROVE**（独立 36/0 forward 测试、restart、fmt、clippy 全绿，非空洞验证）。
- 整合 `integrate-supervised-forward-a.md`：两个 commit cherry-pick 到 main `b0408ef7…`，diff 4 文件 +1337/−29；relay push 验证 remote 一致；未建 tag。阶段 B/C（真实 sshd e2e、`health.target` 实际拨测、allowlist、事件/面板可见性）不在本版。

## 3. 发布事实（measured）
- 首次尝试保留：`execute-2.0.35.md` 记录 CI run `47054004630` = failure（3 个 forward 测试 + 1 个 MCP schema 测试为真实失败），按规则停止，无 rerun、无 tag/draft；仅测试修复 `693c48e0` 经 APPROVE 整合后重试。
- tag `v2.0.35`：annotated 对象 `180c1faf1dbbe4ab71ef4fce36b88f25face32b0` → peeled `dfe9b2b2…`；direct push 成功、relay `ls-remote` 与 API 双重验证。
- CI `47062032792` = push/main `completed/success` attempt 1，5 jobs 全绿、0 rerun；installer `47063368683` = push/v2.0.35 `completed/success` attempt 1、0 rerun。
- draft/release `467435445`：16 资产全 `state=uploaded`；finalize 后 `draft=false`/`prerelease=true`/`published_at=2026-12-03T08:48:34Z`，16 assets。
- finalize：HOLD smoke → 单次 `--execute --phase draft` `DRAFT_VERIFIED` → 单次 finalize `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`、`pointer_last=true`；无 substantive Refusal、无重试。
- `public-asset-source.json` 16/16 资产 `endpoint=web`（`asset_id=null`，redirect_hosts=`release-assets.githubusercontent.com`，redirects=1），即公共资产源回退路径覆盖全部资产，无 api 资产端点调用；size/sha 全匹配，未发生额外传输回退。

## 4. 指针 / 公共验证 / 设备 / console / installer staging
- 指针 `https://console.saisi.online/installers/release-canary.json`：605 B，version 2.0.35，bytes sha256 `d04847aecb71136e463723a9770025847dc7241f9755c40e81db19ff706cae28`（自 `60b4c5c4e5b56f9a083d6491b3b9350ada3a2236e279ada657154e9311d43376` 提升）；device exe 24,554,496 B sha `9448db55012bc24c680f748e884a62fbd58af0e760d8a997b7a28cadc7a909de`。
- 16/16 leaves HEAD 200 且尺寸匹配（base `https://console.saisi.online/installers/releases/v2.0.35/canary/`）：setup 93,462,415 B、console exe 8,615,936 B、7 sidecar、READY 65 B、SHA256SUMS 1405 B；READY → SHA256SUMS → 资产、指针 → device exe 哈希链完整；`public-verify-2.0.35.json` verdict PASS，0 5xx。
- 9VH92BJ（pid 58960）与 84T3LIN（pid 20984）device 均 2.0.34 → **2.0.35/canary** applied，`current/previous` 2.0.35/2.0.34、`rolledBack: []`；CPH4KB2 离线未触碰。
- 9VH92BJ console **2.0.35**：exe sha `15f4d16dc982ea17f85e0312c0bdaeadfd22bd55cecc6ee72463e7aa7d2b948b`（8,615,936 B），旧 exe 备份 `.bak-2.0.34`；installer staging `SummriseSetup-2.0.35-canary.exe` 93,462,415 B sha `49677b6be2070fc10d35f8bf7c6ad2a7ff1d47caea070780f839d3168f134df6`，`/installer` 报 2.0.35。

## 5. 验证命令
```sh
git ls-remote origin refs/tags/v2.0.35                                   # 180c1faf… → dfe9b2b2…
curl -sS https://console.saisi.online/installers/release-canary.json | sha256sum  # d04847ae…e28
curl -sS https://console.saisi.online/health                             # "version":"2.0.35"
```

## 6. 证据
`.superpowers/sdd/round36-release/`: `implement-supervised-forward-a.md`、`review-supervised-forward-a.md`、
`implement-supervised-forward-a-fix.md`、`review-supervised-forward-a-2.md`、`integrate-supervised-forward-a.md`、
`execute-2.0.35.md`、`fix-2.0.35-ci.md`、`review-2.0.35-ci-fix.md`、`integrate-2.0.35-ci-fix.md`、
`execute-2.0.35-retry.md`、`result-2.0.35-retry.json`、`gate-api-verify-2.0.35.json`、
`finalize-2.0.35.md`、`evidence-2.0.35/release-final-xcdgsgk2/{result.json,pointer-promote.json,public-asset-source.json}`、`public-verify-2.0.35.json`。
