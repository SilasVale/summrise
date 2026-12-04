# 2.0.38 发布尝试记录（2026-12-04，**失败 / 未发布**）

> **本文件不是成功发布记录。** 2.0.38 在 publication 之前被放弃：installer 因产物体积上限失败，
> 16 资产 draft、finalize、公共指针提升、设备与 console 升级均**未发生**。失败的 `v2.0.38` tag
> 按 2.0.27/2.0.28/2.0.29 先例**保留、不重写、不删除**；下一个发布版本是 **v2.0.39**，其成功记录
> 由单独任务撰写（`plan-2.0.39.md:5,7,52-58`）。本记录只写已由证据证实的事实，不推测任何未发生的 id。

## 1. 结论（实测）

| 项目 | 结果 | 证据 |
|---|---|---|
| 冻结源 | `origin/main` = `ad94e78bed0fcfd1bfe64e7ac538106cdd288134` | `release-2.0.38-tag-installer-draft.md:17-20` |
| CI | ci run [`47265414815`](https://github.com/SilasVale/summrise/actions/runs/47265414815) attempt 1 `completed/success`，5/5 jobs、0 failed step，04:17:00Z→04:29:32Z | `release-gate-status.md:12,20,29-37` |
| tag | annotated `v2.0.38`，tag object **`2bb8163a39780b46f23876e4cf2c86ba0a071ec0`** → peeled `ad94e78b…`；tagger `SilasVale`，message `Summrise 2.0.38`，1796360531 +0000；已 push 并 `ls-remote` 校验；**保留未改** | `release-2.0.38-tag-installer-draft.md:26-35`；05:46Z `postrelease-2.0.38b.final-http.txt:10-16` |
| installer | run [`47270893396`](https://github.com/SilasVale/summrise/actions/runs/47270893396) attempt 1 `completed/failure`，05:02:24Z→05:23:34Z，job `144832935794` | `installer-2.0.38.{run,jobs,job.log,result}.json`；`release-2.0.38-tag-installer-draft.md:37-58` |
| draft / 16 资产 | **不存在**（`GET /releases/tags/v2.0.38` → 404；无 release id、无 SHA256SUMS/READY/inventory） | `release-2.0.38-tag-installer-draft.md:8-13,89-92` |
| finalize | **未执行**（未生成 config、未预建证据目录、未 HOLD / draft / finalize、无 Refusal） | `release-2.0.38-finalize.md:1-22,86-94` |
| 公共指针 | **仍是 2.0.37**：605 B、raw sha256 `bf37d515fbb9aff80860852f3b2bedd3eaebf55123620b563bf8ab558aa63533`；两次 GET 字节一致（05:46:23Z） | `postrelease-2.0.38b.{final-http.txt,ptr1.json,ptr2.json,gates.json}` |
| 设备 / console | **未升级**：console `/health` 与页面 meta 仍 `2.0.37`，`/installer` 仍 `SummriseSetup-2.0.37-canary.exe`；两机仍 2.0.37；CPH4KB2 离线 2.0.0 未动 | `postrelease-2.0.38b.final-http.txt:17-24`；`post-release-2.0.38-executed.md:22-25` |

## 2. 已合入 main 的交付内容（内容本身有效，但**未随 2.0.38 发布**）

以下改动均在 `ad94e78b…` 之前的 first-parent 链上，已由各 lane 证据确认；它们会在 v2.0.39 的发布链中重新取证，
不得据此声称 2.0.38 已发布。

- **面板 P2 四项已闭合**（源 `091a59cf2a8e4d8335990b0a1b230a0f43f05aa1`，main `6a566e0b…`）：C5 最近事件表头改 `th scope="col"`；C2 禁用控件用 `aria-describedby` 指向视觉隐藏的原因短句；C3 选中导航/按钮/hover 的字面色值改为 `var(--panel)` / `var(--ink)` / `var(--line-strong)` / `var(--accent-soft)`，删除 4 条冗余 dark 覆盖，唯一有意变化是 dark secondary hover 改为 `var(--accent-soft)`；C1 Machine details 可见文案去开发者化（`pid 4242` → “Running”，原始键只留在 Copy diagnostics）。评审 APPROVE；panel 150/0/1、p2 4/4、semantic 36/36、布局 6 页 × 390/1280 零失败。
- **扩展 a11y 门已在 CI 强制失败闭合**（源 `dc71ec42a02d4cb184354d4a9993f8ee5848bbf0`，main `a1a5ea8d2ac23b438485ca9330a630adbaa19320`）：`.github/workflows/ci.yml` 新增 `the extended device UI a11y gate (real Chrome)`，不降阈值、不加 `continue-on-error`；observed runs `47221773062` / `47232357704` / `47244323043` 均 a11y 25/25。
- **首次让 installer 内置 pinned headless-shell pack**（main `2094257e…`，源 `d6c150c7…`）：`prepare browser pack` 失败闭合地下载 Chrome for Testing `158.0.8120.0`，`chrome-headless-shell-win64.zip` sha256 `1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736`（129,166,143 B），并把 `-DBROWSER_SOURCE` 传给两处 makensis；代价是 setup 体积约 +100 MB。本次 installer 的 step 13 已实测 success（见 §3）。
- **Forward B1 supervised-forward 修复**（源 `87c64b7c` → main `737add67`；源修复 `2f7f0d68` → main `4edf0175`；证据 commit `512d2bbb`，评审 REQUEST CHANGES → APPROVE）：load 与 dial 共用同一 `effective_health_target` 归一化/拒绝逻辑；`probe_both` 两半探测共用一个 timeout 与一个 cancel select；失败原因由 `ProbeVerdict` 携带；allowlist 强制 0600（group/other 可写或 setuid/setgid/sticky 即 fail closed）；`append_update_event` 先 `create_dir_all(data)`。另含加锁只追加事件日志与 `state.get` / `/api/panel` 的增量 `forwardEvents` 快照。
- **console committed-page 重建**（main `6703ea338626d29eaba77cd2d6610ab48da05833`）：B1 改了 `ForwardRules.test.tsx` / `forwardApi.ts` 但未重建 `dist/index.html`，使 CI step `the committed page is this source` 确定性失败；重建后该步在 `47265414815` 为 success。
- **a11y gate P0 加固**（main `34a1134634a4dcb79be8820687facd4b29c004e5`）：给 `/json/list` 取流加有界重试，修掉真实 CI 的 CDP 瞬时 `fetch failed` flake；该 step 在 `47265414815` 恢复 success，且未改 `.github/workflows/ci.yml`（blob 与 `512d2bbb` 相同）。
- **memory guard 与 pack 演练脚本**（main `7c3127e9fdb2f838e03c41eac2c347343e7206f4` / `ad94e78b…`）：`docs/operations/gate-memory.md`、`scripts/gate-resource-guard.sh`、`scripts/kill-orphan-browsers.sh` + 测试（评审 APPROVE）；`scripts/rehearse-browser-pack.sh` + `docs/operations/device-browser.md`（评审 APPROVE，`bash -n` 与离线正例 PASS，pin 与 sha `1bdd1b02…` 一致）。

## 3. installer 失败链（精确根因）

- step 13 `prepare browser pack` **success**：日志 `browser pack: Chrome for Testing 158.0.8120.0 sha256=1bdd1b02… bytes=129166143`；`-DBROWSER_SOURCE` 传入 makensis。
- step 14 `build the installer` / step 15 `sign the installer` / step 16–18 安装、卸载、上传 setup 均 success；setup 实测 **186,867,464 B**（≈186.9 MB；2.0.37 packless 为 93,484,808 B，增量约 93 MB 即内置浏览器包）。
- step 20 `stage and verify every final release byte` **failure**（`installer-2.0.38.job.log:2750-2752`）：

  ```
  actual setup bytes: 186867464
  release-bundle: verify-artifact failed (exit 1): summrise-release: cannot verify the artifact:
    D:\a\_temp\release-bundle\SummriseSetup-2.0.38-canary.exe has 186867464 bytes; expected 1..=134217728
  ```

- step 21（authority gate，负责创建并填充 draft）`skipped`；step 22 级联 failure。因此**没有 16 资产 draft**，也没有任何 inventory / SHA256SUMS / READY / release id 可供 finalize 读取。
- 根因是确定性的 128 MiB 产物上限，不是 flake：`device/release/src/verify.rs:18` 的 `MAX_ARTIFACT_BYTES`、以及 `scripts/finalize-release.py:19` 的 `MAX_BYTES=128*1024*1024`、`:53 asset_map()`、`build-finalize-config.py:195`。即使 draft 存在，finalize 也会以 `asset bytes/state invalid: SummriseSetup-2.0.38-canary.exe` Refuse。按任务失败规则**未 rerun installer**、未手改指针或锁。

## 4. 未发生事项与已知限制

- **没有 2.0.38 成功发布**：无 draft、无 finalize 结果、无公共指针提升、无 16 leaves、无设备/console 升级；本文件不得被读作成功记录。
- **回滚边界**：device 升级是 forward-only（版本化 install 的 `current`/`previous`，无降级）；console 回滚靠 `.bak-*`；公共指针只能经 finalize CAS 改动；已发布的 tag/release 不可改写。本次**没有线上状态改变**——失败的 `v2.0.38` tag 保留，不迁移、不删除；没有任何发布物需要回滚。
- **CPH4KB2 离线**（2.0.0，`last_seen_ms=1794678465796`），本轮未触碰。
- **Rust browse P1 未入版**：`b29f83ba` / `0fa009fd` 实测非 `512d2bbb` 祖先（`release-notes-2.0.38.md:140-145`），仍在 worktree `feat/browse-adapter-rust`，无 push；`plan-2.0.39.md:19-21` 仍列其为待合入 lane，不得计入 2.0.38。
- **Forward B2 UI 留 2.0.39**：lane B + 重建 dist 只落在本地分支 `integrate/forward-b2-lane-b` 的 `d5836939e4775b26d5945c7ac27e15733c77d3d5`，**NOT pushed / HELD**。
- 本机 browser-dependent 二进制测试组与真机外观复核仍是静态限制（见 `limits-defer-2.0.38.md`）。

## 5. 后续（修复 lanes，属 v2.0.39）

- **P0 产物体积上限修复**：task-508 在 base `ad94e78b` 上把 `verify-artifact`、`scripts/verify-release.sh`、`scripts/finalize-release.py`、`build-finalize-config.py` 的 128 MiB 上限一致提高到 512 MiB，并加 512 MiB 与 186,867,464 B 的边界测试；这是任何新 tag/installer 的硬前置。
- 其余 2.0.38 冻结期暂缓的 lanes（a11y gate P0 lane B、Forward B2 lane B/C、panel label 清理、390 遮挡修复、browse broker/adapter 安全修复）按 `plan-2.0.39.md` §2 的单一 writer 顺序合入，每个新 SHA 都要重新取证 attempt-1 绿 CI。
- **v2.0.39 成功记录**将由独立任务在真实 draft / finalize / 指针提升 / 部署完成后撰写；本文件不预填其任何 id。

## 6. 证据索引

以下路径相对 `.superpowers/sdd/round36-release/`（gitignored）：

`release-2.0.38-tag-installer-draft.md` · `installer-2.0.38.{poll.log,run.json,jobs.json,job.log,result.json}` ·
`release-2.0.38-finalize.md` · `ledger-2.0.38-release.md` · `finalize-2.0.38-checklist.md` ·
`release-gate-status.md` · `ci-main-watch-next.md` · `post-release-2.0.38-executed.md` ·
`postrelease-2.0.38b.{gates.json,poll.log,final-http.txt,ptr1.json,ptr2.json}` ·
`release-notes-2.0.38.md` · `limits-defer-2.0.38.md` · `plan-2.0.39.md`；
交付内容 lane 证据：`integrate-panel-p2.md`、`review-panel-p2.md`、`panel-p2-followups.md`、
`integrate-a11y-gate-ci.md`、`ci-a11y-gate-watch.md`、`integrate-browser-pack.md`、
`browser-pack-pipeline.md`、`forward-b1-implementation.md`、`review-forward-b1-fix.md`、
`integrate-console-dist.md`、`integrate-a11y-p0.md`、`integrate-memory-guard.md`、
`review-memory-guard-v2.md`、`integrate-pack-rehearsal.md`、`review-pack-rehearsal.md`、
`verify-main-ad94e78b.md`。发布机制见 [Releasing, and proving it landed](RELEASE.md)。
