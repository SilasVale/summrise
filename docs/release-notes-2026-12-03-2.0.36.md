# 2.0.36 发布记录（2026-12-03，发布事实待证据）

## 1. 摘要
本篇只记录 round 36 已由证据证实的产品侧改动。tag、CI、installer、draft、finalize、公共指针、16 个叶子、
设备与 console 的 2.0.36 版本等**发布事实在本文写作时尚无证据**，一律不填写、不推测；待执行车道的
`finalize-2.0.36.md` / `public-verify-2.0.36.json` 出现后再按实测值追加（见 `.superpowers/sdd/round36-release/docs-2.0.36-draft.md`）。

## 2. 用户可见变化（证据见 §6）
- **S5 纯白 + 软卡片最终面板（扁平侧栏）**：白色画布 `#fff`、20px 卡片圆角、双层软阴影加内高光，
  线/墨色 `#ececf0`/`#d9d9de`/`#1d1d1f`，最小标签 12px、控件 32px；身份卡 + 四个 `?view=` 扁平侧栏，
  机器卡不再是链接，移动端四标签栏；`BRAND_MARK` 未改。证据写作时为未推送分支 `feat/final-panel`
  （HEAD `5d1e68e09a1140106ae89eb1ade30cdae68a47c0`），独立评审结论 **REQUEST CHANGES**，
  因此**不声称已随 main tip 发布**。
- **浅色终端满足 AA**：终端优先读 `document.body` 的计算 token（回退 `:root`），浅/深各声明 16 个 ANSI
  角色，随 `prefers-color-scheme` 重着色；实测浅色 4.72–16.83:1、深色 6.24–15.14:1，最低 4.72:1，
  无角色低于 4.5:1。
- **页脚贴底与移动端/a11y 修复**：桌面 `bottom == 778px`、移动 `bottom == 800px`（标签栏之上）；
  小字统一 ≥12px，移动端标题省略号、抽屉 Escape 关闭并归还焦点、live 标签 roving `tabindex`
  与方向键/Home/End、`role="dialog"`/`aria-modal`、主列表 `inert`；重复 `id="copy-status"`
  拆为作用域状态区；页脚指向 `?view=machine#machine-details` 并展开 `<details>`；统计条 `role="group"`。
- **浏览器门禁与终端 Close 修复（已在 main）**：移除禁用按钮透明度衰减，使标签对比度 ≥4.5:1
  （`--faint #6f6f74` on `--panel-2 #f6f6f8` = 4.63:1）；零尺寸装饰字形仅从*文字*审计排除（测量修正，
  非阈值放宽）；`termClose.disabled = !session` 在每次 attach 时重设；恢复 V2 下限（13px/12px 文字、
  32px 控件、可见 Activity 标签、AA 静音标签 5.496:1、`box-sizing:content-box`、13px 有界窗口说明）。
- **main CI 修复（已在 main）**：390px 溢出由 `.local-workspace-body` 单一滚动容器 + sticky
  `.statusbar` 修复，桌面不变；`style_sheet()` 恢复 console 规范 CSS 前缀，使 `layoutContract.test.ts`
  无需改断言即可通过。
- **状态栏重设计**：旧 `v0.1.0 · stable … panel` 改为底部栏 `Running · this machine only |
  v<版本> · <渠道|dev build> | Machine details`；PID、token 路径与命令移出首屏，开发版标 `dev build`。

## 3. 升级方式
- 已入 `origin/main` 的 fast-forward 链：`d76d4ea7` → `60630ea921886f84010bb218a245c9accd906b2a`
  （状态栏，cherry-pick `262fee11`，树相同）→ `315df1a492f406a94e6c9dce9337a4285865dbc9`
  （浏览器验收修复）→ `5a26fced518a63ab635880af663c324258da6268`（main CI 修复）。
  更新到包含 `5a26fced…` 或更新的 main tip 后重建 device 二进制与 console web 资源并刷新面板。
- S5 最终面板在上述证据中仍属未集成分支，须以其评审/整合结果为准，不在此提前宣告包含。
- 证据未记录需要新的安装开关、配置项或发布标签；各整合提交未创建/推送 tag。

## 4. 已知限制
- 本机布局/浏览器门禁受宿主限制：`/usr/bin/google-chrome`（148）无法开调试端口，门禁须用
  `CHROME=/home/zss/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome`（CfT 159，真实浏览器门禁需
  `--no-zygote`）；`panel-workspace-browser` 在受控 Stop 后 `409 browser_stopped`，父提交同样复现，
  属宿主浏览器注册表/CDP 限制；依赖浏览器的二进制测试组在本机同样无法通过。
- 最终面板独立评审仍列深色 P1/P2（深色卡片圆角/软影、禁用文字 3.96:1 / 4.41:1、重复 “New terminal”
  CTA、桌面 `.local-nav-icon` 空槽、空态文案不一致、页脚命中区 88×17px等）；收尾 polish 在任务板
  task-319 进行中，未视为已修复。
- 视觉证据基于 SSR fixture（视图由只读 shim 切换、无 `/api/*` 服务、ANSI 由测试 hook 写入、
  深色为 CDP 模拟、主门禁走 `file://` 且外链不加载）。

## 5. 验证命令（证据中的实测值）
```sh
cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device \
  panel -- --test-threads=1 --skip panel_browser_api      # 192 passed / 0 failed / 1 ignored
node --test scripts/panel-workspace.test.mjs scripts/device-ui-semantic.test.mjs  # 96 passed / 0 failed
CHROME=<CfT159> node --test scripts/device-ui-a11y.test.mjs                       # 18 passed / 0 failed
cd device/console/web && ./node_modules/.bin/vitest run   # 92 files / 1907 tests passed
cargo fmt --all -- --check                                # exit 0
```

## 6. 证据
以下路径相对 `.superpowers/sdd/round36-release/`：`release-notes-2.0.36.md`、
`final-panel-visual.md`、`fix-final-panel-a11y.md`、`review-final-panel.md`、`panel-detail-qa.md`、
`integrate-statusbar.md`、`integrate-browser-acceptance.md`、`review-browser-acceptance.md`、
`integrate-main-ci-fix.md`、`docs-2.0.36-draft.md`（占位与填充规则）。发布事实证据
`finalize-2.0.36.md` / `public-verify-2.0.36.json` 在写作时不存在。
