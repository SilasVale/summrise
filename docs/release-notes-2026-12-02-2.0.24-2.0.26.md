# 发布记录 2026-12-02 — 2.0.24 canary 与 2.0.26 官方 prerelease

本记录覆盖两套各自独立验证的产物：私有 canary 2.0.24（已部署两台设备）与官方 GitHub prerelease 2.0.26。二者源码同源（`ad9e8bb9` = 2.0.24 代码 + 仅测试修复），但 CI 重建的二进制并非逐字节相同；机器实际运行仍为 canary 2.0.24。

## 1. 2.0.24 — 私有 canary（已部署）

- 设备 exe `summrise-device-2.0.24.exe`：sha256 `f73008d2605622faa9272f412f2916d8cefa24a9cebcc8821ee672cfd6d78ef5`，23,968,768 B。
- 安装包 `SummriseSetup-2.0.24-canary.exe`：sha256 `a659d89929074188d58e79533ba367f26425ade9f21284987e09122e713a0177`，9,377,045 B（publisher 签名通过）。
- 私有指针 `release-canary.json`：2.0.24/canary，JSON sha256 `dcb89a0eeab2e0eff51403151888ad830860c8020d798b454e4e81b9ed984296`（562 B），artifact `f73008d2…78ef5`。
- `verify-release` EXIT=0（`verify-release: ok`；首次 EXIT=1 源于陈旧 in-tree 工具，非产物问题）。
- 回滚副本 `release-canary.json.prev-2.0.24` = 2.0.21。
- 证据：`.superpowers/sdd/round36-release/post-publish-2.0.24.md`、`.superpowers/sdd/round36-release/FLEET-TRUTH.md:22`、`.superpowers/sdd/round36-release/final-gates-2.0.24.md`。

## 2. 2.0.26 — 官方 GitHub prerelease

- Release id `466470181`，tag `v2.0.26` → `ad9e8bb922a7dc3c79eb06752d8037c4d5af979e`（annotated tag 对象 `d237b2cc…`）；`draft=false`、`prerelease=true`、`published_at=2026-12-02T15:13:00Z`。
- 资产 **16/16**；未认证公开 GET 返回 200，资产体积与 API 元数据一致。
- 官方设备 exe sha256 `acd1a5d94fe8410222b2e344c9fb8509b28bc2f2b03270e5b8ba7e3b880ea0d6`（≠ 2.0.24 的 `f73008d2…`）。
- CI run `46900963400`、installer run `46901034730`：attempt 2 均 `completed/success`（5 job 全绿、Windows installer job 成功），head SHA 同为 `ad9e8bb9`。
- 源码同源：`ad9e8bb9` 相对 2.0.24 仅含测试修复 —— `device/launch/tests/windows_lifecycle.rs:975` 放宽已关闭 session 的读断言（txn guard 先拒绝，`txn_required` 属正确安全策略，非产品缺陷），无产品代码改动。
- 证据：`.superpowers/sdd/round36-release/publish-2.0.26-github.md`、`.superpowers/sdd/round36-release/ci-rerun-2.0.26.md`、`.superpowers/sdd/round36-release/verify-2.0.26-public.md`、`.superpowers/sdd/round36-release/lifecycle-fix.md`。

## 3. 部署矩阵

| 目标 | 版本 / 渠道 | 结果 | 时间 (UTC) | 证据 |
|---|---|---|---|---|
| DESKTOP-9VH92BJ console | 2.0.24 | VERIFIED，health ok；备份 `.bak-2.0.20` | 13:51:36Z | `.superpowers/sdd/round36-release/desktop9-console-2.md` |
| DESKTOP-9VH92BJ device | 2.0.24/canary | VERIFIED，staged exe = `f73008d2…`；冒烟 PASS | 12:32:37Z | `.superpowers/sdd/round36-release/desktop9-FINAL.md` |
| DESKTOP-84T3LIN device | 2.0.21 → 2.0.24/canary | VERIFIED，pid 8592→2616；冒烟 PASS | 14:20:10Z | `.superpowers/sdd/round36-release/desktop84-deploy.md` |
| DESKTOP-84T3LIN 自动更新 | `update.json` 117 B / sha `AD4DA6BB…` | DONE，启动 check + 显式检查 `up_to_date 2.0.24` | — | `.superpowers/sdd/round36-release/desktop84-autoupdate.md` |
| 私有 canary 指针 | 2.0.24/canary | VERIFIED，未随 2.0.26 移动 | — | `.superpowers/sdd/round36-release/FLEET-TRUTH.md:22` |
| 公共 installers 指针 | 2.0.20（陈旧） | VERIFIED gap / PENDING fix | Last-Modified 2026-11-24 | `.superpowers/sdd/round36-release/FLEET-TRUTH.md:23` |
| 官方 GitHub release | 2.0.26 prerelease | VERIFIED，16/16 资产 | 15:13:00Z | `.superpowers/sdd/round36-release/verify-2.0.26-public.md` |

同日舰队/渠道真相汇总见 `.superpowers/sdd/round36-release/FLEET-TRUTH.md`、`.superpowers/sdd/round36-release/FINAL-REPORT-2026-12-02.md`。

## 4. 已知限制

1. 公共 installer 指针仍为 **2.0.20**（公共 console 页面已是 2.0.24，官方 release 已到 2.0.26）；属 **finalizer 管理**，因缺真实 `nginx-static-v1` mapping receipt（`mapping.confirmed=true`、`root_author=lead`、路径匹配）finalize 为 NO-GO，本次未触碰指针。证据：`.superpowers/sdd/round36-release/draft-options-2.0.26.md`、`.superpowers/sdd/round36-release/decision-record.md`。
2. **forward-only / 不可降级**：旧签名被拒（exit 4 `Refused`），不 stage、不回滚；`.prev-2.0.24` 仅保护尚未升级的设备。证据：`.superpowers/sdd/round36-release/desktop84-FINAL.md`。
3. **非逐字节相同**：官方 2.0.26 二进制为 CI 重建（`acd1a5d9…`），与 2.0.24（`f73008d2…`）不同，仅源码同源。证据：`.superpowers/sdd/round36-release/FLEET-TRUTH.md:98`。
4. 2.0.26 release body 仍带陈旧 `"; not published."` 措辞（与 `draft=false` 不一致），未修改。证据：`.superpowers/sdd/round36-release/verify-2.0.26-public.md:41`。

## 5. 验证命令

```
git -C <repo> rev-parse main                         # 基线 4852fe2a…
git -C <repo> ls-remote origin refs/heads/main
git -C <repo> show-ref --tags                        # tag v2.0.26 未改动
git -C <repo> rev-parse 'v2.0.26^{}'                  # → ad9e8bb9…
sha256sum <artifact>/summrise-device-2.0.24.exe       # f73008d2…
sha256sum <artifact>/SummriseSetup-2.0.24-canary.exe  # a659d899…
curl -s https://api.github.com/repos/SilasVale/summrise/releases/466470181
dsh state.get                                        # 设备 live 版本 / health
```

## 6. 证据索引

- 发布与指针：`.superpowers/sdd/round36-release/publish-2.0.24.md`、`.superpowers/sdd/round36-release/post-publish-2.0.24.md`、`.superpowers/sdd/round36-release/push-2.0.26.md`。
- 舰队与限制：`.superpowers/sdd/round36-release/FLEET-TRUTH.md`、`.superpowers/sdd/round36-release/FINAL-REPORT-2026-12-02.md`。
- 测试修复与 CI：`.superpowers/sdd/round36-release/lifecycle-fix.md`、`.superpowers/sdd/round36-release/ci-rerun-2.0.26.md`、`.superpowers/sdd/round36-release/ci-fixes.md`。

## 7. 2026-12-02 追加 — 2.0.27 失败记录与 2.0.28 官方尝试（finalize FAILED / NO-GO）

- **2.0.27（保留失败记录，未改写）**：tag `v2.0.27` 对象 `23c62fea226a91034ab69e4f42ccd282ccb8ee65`、peeled `5b69ba3f642ee190b393b05a2b6e53af7a73ab07`；CI run `46921607942`（main）step 27 `the device UI passes browser acceptance` 失败，installer run `46921787024` step 20 draft-authority guard 下游失败；无 draft / 16 资产、未 finalize、指针未动。根因为全局 `CHROME` 把 setup-chrome 的 Chrome for Testing 158 强加给 Rust 验收（`panel-workspace-browser`）。证据：`result-2.0.27.json`、`execute-2.0.27.md`、`finalize-2.0.27.md`、`browser-gate-2.0.27.md`。
- **2.0.28 修复**：`f97ca132`（ci-browser-fix 工作树）cherry-pick 到 main 为 `65c84909664153607e4b46f4804b99e62eeec9db`「ci: scope browser gate CHROME to the node regressions step」，仅改 `.github/workflows/ci.yml`（7+/4-）；CAS `update-ref` 后经 relay push，远端 main 验证相等；tag 创建不属于该提交。证据：`integrate-browser-fix.md`。
- **2.0.28 官方尝试（失败记录）**：annotated tag `v2.0.28` 对象 `7cae52098db4e3785273a14168fe89b94665e568`、peeled `65c84909…` 已 push；CI run `46927624865` 在 step 26 同一 `panel-workspace-browser` 真实浏览器交互失败（artifact `15632541672`，66/66 cases、36/37 interactions），installer run `46928903319` step 20 下游失败；`GET /releases/tags/v2.0.28` 404、无 draft id、**无 16 资产/16 leaves 落盘、无 publish**。按规则未 rerun。证据：`execute-2.0.28.md`、`result-2.0.28.json`、`watch-2.0.28.md`。
- **finalize 结果：FAILED / NO-GO（未执行）**：WAIT 门禁未清，未运行 `--execute --phase draft` 或 `--phase finalize`，无 CAS / 指针写入 / GitHub PATCH；**公共指针未移动，仍为 `2.0.20`/canary**（文档 sha256 `fc35232c31c5dada8cea354b0385bb8f7dc4998b1e4cb4479bbbdde4c007567d`，605 B），console 页面与设备不变。v2.0.28 tag 仅为保留的失败记录；解锁需新版本（如 v2.0.29）。证据：`finalize-2.0.28.md`、`pointer-live-before-2.0.28.json`。
- **设备**：仍为 2.0.24/canary，forward-only（旧签名被拒、不 stage、不降级）；官方 tag 不改变机器版本。证据：`device-selfcheck.md`、本文 §4。
- **公共 2.0.20 安装包修复**：块级损坏的 `SummriseSetup-2.0.20-canary.exe` 已由候选副本恢复为声明哈希 `f1cfc9d94d159bb86f23be7d9ee8e2ee6dff00b6897d7c2d4f6fc92b96c85dbd`，`sha256sum -c SHA256SUMS` 14/14 OK、公共 URL 全量下载哈希一致；未 re-sign、未改指针。证据：`public-2.0.20-setup-fix.md`。
- 结论：**2.0.28 不是已发布版本**；指针 2.0.28 与 16 leaves 均未发生，勿据此升级。

## 8. Failed attempts (retained records) — 2.0.27 / 2.0.28 / 2.0.29

All three tags are pushed annotated objects **retained as failed release records**: forward-only,
never deleted, rewritten or re-tagged. No draft, 16-asset inventory, publish, finalize or pointer
write for any attempt. No CI job was rerun (real failure ⇒ STOP). In all three the installer failed
at step 20 `verify the complete draft authority and stop for Root same-host delivery` — a
downstream authority guard red because main CI is red, not an independent product failure.

- **2.0.27** — tag object `23c62fea226a91034ab69e4f42ccd282ccb8ee65`, peeled
  `5b69ba3f642ee190b393b05a2b6e53af7a73ab07`. CI run `46921607942` (push/main) failed step 27
  `the device UI passes browser acceptance`: `device UI browser gate failed (Some(1))`
  (`device/src/http.rs:8865:9`); artifact 66/66 cases / 36/37 interactions, sole failure
  `panel-workspace-browser` "Open new tab did not list the real target". Root cause: the global
  `CHROME` export from `browser-actions/setup-chrome` (Chrome for Testing 158) forced the Rust gate
  off its green self-resolved headless-shell path. Fix applied: scope `CHROME` to the Node
  regressions step (patch `f97ca132` → main `65c84909`, only `.github/workflows/ci.yml`).
  Installer run `46921787024` failed step 20; no draft.
- **2.0.28** — tag object `7cae52098db4e3785273a14168fe89b94665e568`, peeled
  `65c84909664153607e4b46f4804b99e62eeec9db`. CI run `46927624865` failed step 26
  `the device UI passes browser acceptance`; artifact `15632541672` 66/66 / 36/37, sole failure
  `panel-workspace-browser` "real browser page change did not produce a distinct cast frame".
  Root cause: scoping the env var left `setup-chrome`'s `addPath` prepending CfT 158 to PATH for
  later steps; Rust gate and Node driver resolved browsers independently and the 10 s cast-frame
  wait could expire. Fix applied (deterministic gate fix) `b65f3088` → main `c7253c4e`: remove
  `setup-chrome`/step-level `CHROME`, pass the Rust-resolved browser to the Node child via
  `.env("CHROME", &chrome)`, raise the cast-frame wait 10 s → 30 s. Installer run `46928903319`
  failed step 20; no draft.
- **2.0.29** — tag object `dbdac530e21e4b052450cfa22d5e2cdfe4d30592`, peeled
  `c7253c4e62fd74cd7202828705593906d1fafaa0`. CI run `46932758607` failed on real, non-transient
  errors: `error[E0382]: borrow of moved value: chrome` at `device/src/http.rs:8852:32` —
  `.env("CHROME", &chrome)` borrowed `chrome` after `with_chrome(..., chrome, ...)` moved it — in
  the device-core and Windows-lifecycle jobs; browser-evidence artifact was never uploaded.
  The console-web failure (`RunsPage` Escape-focus, 1906/1907 tests) is a focus-timing flake:
  identical source passed at `65c84909`, no console code changed. Fix applied (E0382 borrow fix)
  main `105f9248` "test: keep the browser gate CHROME env alive after registry handoff": clone
  `chrome` to `chrome_env` before the move and use `.env("CHROME", &chrome_env)` in
  `device/device/src/http.rs` (3 lines); `cargo check`/`cargo fmt` pass. Installer run
  `46932916991` failed step 20; no draft.

**Unchanged truth:** public installer pointer still version `2.0.20` (605 B, sha256
`fc35232c31c5dada8cea354b0385bb8f7dc4998b1e4cb4479bbbdde4c007567d`); public console page and both
devices remain at `2.0.24`. Tags stay pushed/untouched — forward-only, never rewritten. Evidence:
`.superpowers/sdd/round36-release/notes-failed-2.0.27-29.md` and the execute/gate/finalize records.

## 9. Official channel promotion BLOCKED — stop condition reached (2026-12-02)

Official-channel promotion is **BLOCKED**: three consecutive cycles (v2.0.27 → v2.0.28 →
v2.0.29) failed on the same device UI browser gate (`panel-workspace-browser` on modern CI
Chromium), with different per-attempt signatures (global CfT 158 `CHROME` override → cast-frame /
target mismatch → E0382 borrow error). The loop's stop condition (same concrete blocker three
rounds running) is met; no fourth cycle was spun: no v2.0.30 tag, zero `rerun-failed-jobs` POSTs,
no draft in any of the three attempts.

- **Tags retained forward-only:** annotated `v2.0.27` `23c62fea…`→`5b69ba3f…`, `v2.0.28`
  `7cae5209…`→`65c84909…`, `v2.0.29` `dbdac530…`→`c7253c4e…` stay pushed, never deleted or
  rewritten — failed records, not releases; `v2.0.30` was never created.
- **No finalize / pointer promotion:** no config built, no HOLD smoke, no `--execute` phase, no
  GitHub PATCH/publish or pointer CAS. Public installer pointer remains **2.0.20** (605 B, sha256
  `fc35232c31c5dada8cea354b0385bb8f7dc4998b1e4cb4479bbbdde4c007567d`); public 2.0.20 setup exe
  repaired to `f1cfc9d94d159bb86f23be7d9ee8e2ee6dff00b6897d7c2d4f6fc92b96c85dbd`,
  `sha256sum -c SHA256SUMS` 14/14 OK, no re-sign or pointer move.
- **Fleet stays 2.0.24:** console + device on DESKTOP-9VH92BJ, device on DESKTOP-84T3LIN
  (canary); private canary pointer 2.0.24; no device mutation.
- **Official 2.0.26 prerelease remains published:** release id `466470181`, `draft=false`,
  `prerelease=true`, 16/16 assets public; no 2.0.27/28/29 draft or publish.
- **Unblock:** locally-passing target-selection fix in `scripts/device-ui-browser.mjs`
  (`panel-workspace-browser` green on Chromium 159 / modern CI Chromium), then green `ci.yml`
  and `installer.yml` authority, then a NEW cycle (e.g. `v2.0.31`) with a new tag, ids, inventory
  and `pointer_previous`; never reuse/rerun/rewrite the retained v2.0.27/28/29 tags.
- Evidence: `.superpowers/sdd/round36-release/blocked-2.0.30.md:17-78`, `ledger-round7-blocked.md`,
  `ROUND7-INDEX.md`, `execute-2.0.27/28/29.md`, `finalize-2.0.29.md`, `notes-failed-2.0.27-29.md`.

## 10. 2.0.31 — official channel promoted (2026-12-02)

设备 UI 浏览器门禁（target-selection/cast）修复后，2.0.31 走完 tag → CI → installer → draft →
finalize 全链路，公共 canary 安装包指针由 2.0.20 提升到 2.0.31，官方渠道升级成功。

- **本地门禁**：`scripts/device-ui-browser.mjs` 的 target-selection/cast 修复在 `ci/target-fix`
  验证 —— `driver.exit=0`、`test result: ok`，**66/66 cases + 37/37 interactions**（含
  `panel-workspace-browser`），证据 `panel-interaction-fix.md`（`/tmp/panel-fix-gate5.log`）。
- **集成到 main**：两笔 cherry-pick（`2cdee1c7` + `d77aac34`）净补丁仅改
  `scripts/device-ui-browser.mjs`（57+/7-），commit `af0bcc70aa4e3f55995f5bc32043cfda1db0456f`；
  CAS `update-ref` 后直接 push，远端 main 校验相等，未建 tag。证据 `integrate-target-fix.md`。
- **tag**：annotated `v2.0.31` 对象 `509b3a4cc4bb8cec241666e30c549e2d824c557d` → peeled
  `af0bcc70…`，直接 push 成功，ls-remote 与 GitHub API（object/peeled）均相符。
- **CI**：`ci.yml` run `46941570090`（push/main，head `af0bcc70`）attempt 1 `completed/success`，
  无 rerun。URL: `https://github.com/SilasVale/summrise/actions/runs/46941570090`。
- **installer**：`installer.yml` run `46940953313`（head `v2.0.31`）attempt 1 因 CI 仍红在 step 20
  authority 门禁 authority-only 失败（无测试/编译失败，仅 1 字节 CI receipt）；唯一一次允许的重跑
  （HTTP 201）后 attempt 2 `completed/success`，无第二次 rerun。
- **draft**：release id `466773326`（`tag_name=v2.0.31`，`draft=true`、`prerelease=false`），
  **16 资产**全部 `state=uploaded`，保持 draft 待 finalize。
- **finalize**：attempt 5 修正三处前置后成功 —— `release_source_root` 指向 release-0273 源码、
  预建证据目录 `evidence-2.0.31e`、把 RFC-8032 测试向量 pubkeys 换为生产 `launcher`/`release` key；
  HOLD smoke → draft → finalize 各一次 exit 0，状态 `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`，
  draft `466773326` 已发布（`draft=false`），无 Refusal、锁已释放。
- **公共指针**：`release-canary.json` 版本 **2.0.31**，605 B，sha256
  `1b40fd320cbfd947866e98d9ca351b50ef90976790094b1fc7c627dfd718e33c`；
  `/var/lib/summrise/releases/v2.0.31/canary` **16 leaves** 全匹配；公共设备 exe sha256
  `659c04ef3e855783f39f5fd3603fdb946414f34af1084f7858e6cfba6b3a07c0`（24,267,264 B）。
  独立匿名复核：16/16 leaves HEAD 200、7/7 sidecar、READY→SHA256SUMS→资产哈希链全通过（`public-verify-2.0.31.md`）。
- **设备（已升级）**：finalize 后 `device-upgrade-031` 将 DESKTOP-9VH92BJ 与 DESKTOP-84T3LIN 从私有镜像
  2.0.24 切到官方公共 **2.0.31/canary** —— `update.json` 改为
  `https://console.saisi.online/installers/release-canary.json`（129 B，sha `aefead80…`）；两台
  `/api/health` ok / 2.0.31/canary，落盘 exe sha `659c04ef…`，`previous.txt=2.0.24`、旧 exe 保留、
  `rolledBack: []`，启动检查即 applied，无回滚。证据 `devices-2.0.31.md`。
- **console（已升级）**：`console-upgrade-031` 将 DESKTOP-9VH92BJ 本地 console 由 2.0.24 升到官方
  公共 2.0.31/canary —— 落盘 exe 8,591,872 B，sha256
  `727c98085b1103e6945fad9711eb39eaee557c1425b186903a945c1eaab160ac`（== 公共 inventory），
  升级前 exe 备份为 `summrise-console.exe.bak-2.0.24`（sha `3cd09588…81e87`）；计划任务
  `SummriseConsole` `State=Running`；deploy cmd 仅运行一次，exit 0。本地 `/health` 与公共
  `https://console.saisi.online/health` 均 HTTP 200 / `version=2.0.31`，公共页 meta 为
  `<meta name="console-version" content="2.0.31" />`、无 `2.0.20`。证据 `console-2.0.31.md`。
- **最终 fleet 状态**：DESKTOP-9VH92BJ console + device 均 **2.0.31**，DESKTOP-84T3LIN device **2.0.31**；
  DESKTOP-CPH4KB2 离线、未触碰（仍为 2.0.0）。公共 canary 指针版本 **2.0.31**、605 B，sha256
  `1b40fd320cbfd947866e98d9ca351b50ef90976790094b1fc7c627dfd718e33c`；16/16 leaves HEAD 200
  且大小全匹配、7/7 sidecar、READY→SHA256SUMS→资产哈希链通过（`public-verify-2.0.31.md`）。
- **失败 tag 保留**：v2.0.27/28/29 仍是 pushed annotated 失败记录，forward-only、未删未改；
  v2.0.31 为全新周期，未复用/重跑/改写这些 tag（见 §8/§9）。
- **证据**：`.superpowers/sdd/round36-release/{execute-2.0.31.md,finalize-2.0.31e.md,integrate-target-fix.md,devices-2.0.31.md,public-verify-2.0.31.md,console-2.0.31.md}`、
  `.superpowers/worktrees/release-0273/.superpowers/sdd/round36-release/panel-interaction-fix.md`。
