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
