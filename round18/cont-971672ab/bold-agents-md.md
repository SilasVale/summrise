# Bold — 根 AGENTS.md 对现 main 逐条复核后落地

- Worktree: `/home/zss/wt-bold-agents`，自 main `3d2dbbc919b6351f4518563f7a7e16f35418c36e` 新建，分支 `docs/agents-md-landing`（本 lane 独占；未派生任何子 agent；未使用 MCP/device 工具）。
- 底稿（只读，未修改）：`/home/zss/summrise-task59/AGENTS.md`（57 行，任务59 快照）。合入后 task59 整树由 Lead 移除，本报告不删该树。
- 产物：仓库根 `AGENTS.md`（重写，仅保留现行有效规则，每条附证据路径）；本报告与之同一 commit（commit 不 push，hash 见该分支 HEAD / `git log -1`）。
- 结论一句话：task59 稳中有数条已被现 main 的 CI 头部或 PRODUCT/OPERATIONS 吸收（main 曾于 2026-11-12 删除根 AGENTS.md 并把事实迁入 `.github/workflows/ci.yml` 头部，见 ci.yml:1），数条导航/页面事实已演进而过时；新 AGENTS.md 只保留改写后的现行规则 + 指向权威源头的一行指针，不整移植、不复述易漂移数字。

## 逐条处置表（对 main 3d2dbbc9 核实；行号为该快照）

| # | task59 条目（原文要点） | 处置 | 现 main 证据（路径:行/符号） |
|---|---|---|---|
| R1 | `device/` 是 runtime，`docs/superpowers/specs/` 是 design record | 改写保留 | `device/README.md` 运行时地图；specs 目录 46 文件仍在；新文补 landing/scripts/tools 并存事实 |
| R2a | PRODUCT.md 为产品声明：one sentence、model 五名词、five surfaces、eleven design rules；UI 改动必读 | 仍成立保留 | `docs/PRODUCT.md:8` one sentence、`:29` model 表（Capability/Device/Session/Record/Reachability）、`:73` five surfaces、`:111` 起 design rules 共 11 条（:113–139） |
| R2b | plan of record = `docs/design/capability-hub-2026-11-02.md` | 仍成立保留 | 文件存在（52,223 B）；`docs/PRODUCT.md:5-6` 头部仍点名该 plan |
| R2c | README 是 build/run map | 已过时改写 | `README.md` 现为产品首页；`docs/OPERATIONS.md:5` 明言 build/test 内容自 README 移出、README 只做 front page；build/run map 现为 `docs/OPERATIONS.md` |
| R2d | 本文件只载不可从树中发现的规则 | 改写保留 | 自我定义保留，但补「并给已迁走规则的一行指针」，避免指针路径丢失 |
| R3 | 仓库英文写、与操作者用中文交谈 | 仍成立保留（仓内独有） | 现 main 无任何文件重申此约（grep 无命中）；仓库文档/提交均英文（如 `docs/PRODUCT.md`、git log）。约定性规则，无法由树自动验证，原文保留 |
| R4 | READ THE EXIT CODE：cargo pass 行、grep 错行形似静默通过 | 已被 CI 吸收，改指针保留一行 | `.github/workflows/ci.yml:1-3`（「moved here when AGENTS.md was deleted, 2026-11-12」，且已扩展为每套件 pass 行不同）；`console-web` job 的 test-guard 分类测试 ci.yml:295-302（`device/console/web/scripts/test-guard.mjs`，package.json `test` 字段） |
| R5 | RUN THE COMMAND THE OTHER END RUNS | 仍成立保留（仓内独有） | 现 main 无原文重申；`scripts/check.sh:2-11` 头部自述「读 ci.yml 的 device job 命令、不复制」即此规则的落地；console 的另一端是 ci `console-web` job（含真浏览器门） |
| R6 | PREFER RUST，console 为唯一例外 | 仍成立改写保留 | runtime 确为 Rust workspace（`device/Cargo.toml`，20 个 crate）；例外已不止 console：`landing/` 检查脚本、`scripts/*.mjs` 与 `tools/playwright` 门工具、`device/desktop-electron/`（`device/desktop-electron/README.md` 称 optional/legacy Electron shell）。PRODUCT.md 亦有「Not an Electron/npm runtime for the console」限定（PRODUCT.md「What the product is not」末条） |
| R7 | WINDOWS IS THE TARGET；lifecycle 只在 windows-latest；xwin 仅编译检查 | 已被 CI 吸收，改指针保留一行 | `ci.yml:4-5` 头部原文；`device-windows` job `runs-on: windows-latest`（ci.yml:314-316）跑 windows_lifecycle；`device/README.md:48` xwin 命令；`docs/OPERATIONS.md:14-18` 同义 |
| R8 | DISK IS THE CONSTRAINT；`device/target` 涨后清理 | 已被 CI 吸收，改指针保留一行 | `ci.yml:8` 头部原文（one HDD） |
| R9a | Console 是 React 19、Vite 打成单 HTML、`summrise-console` 以 `include_str!` 嵌入、无运行时 Node | 仍成立改写（嵌入者更正） | React `^19.3.1`（`device/console/web/package.json:20`）；嵌入点现为 console-page crate：`device/console-page/src/lib.rs:62` `REACT_PAGE = include_str!(console/web/dist/index.html)`，console 负责挂载；`docs/OPERATIONS.md` Console 段同义（no Node at runtime） |
| R9b | 页面改动需 `scripts/build-web.sh --check`，CI `console-web` 同查、 stale bundle 红 | 仍成立保留 | `scripts/build-web.sh`（--check 以根 pathspec diff `dist/index.html` 判 stale）；ci.yml console-web「the committed page is this source」步 |
| R9c | Console 是 `/` 与 `/app` 的 React 页，legacy server-rendered pages 已消失 | 部分过时改写 | 路由仍在：`device/console-page/src/lib.rs` `static_router`（`/` 与 `/app`，约 :424）；maud 页确于 2026-11-04 删除（`docs/OPERATIONS.md`）。但「gone」已不绝对：server-rendered shell 仍存在于 `device/console/src/http/shell.rs:2`，仅当 `SUMMRISE_CONSOLE_RUST_PAGE=1` 时挂载（`device/console/src/http.rs:209,379`），默认关。新文如实写明、不复活、不冒充 console surface |
| R9d | `/next` 仅存为 redeem `--login-link` 码并落 `/` 的链接 | 仍成立保留 | `device/console/src/http.rs:2330-2336` `login_link` 文档与实现（spend code → cookie → Redirect `/`）；`console-page` root 将带 `code` 查询转发 `/next`（lib.rs root 函数） |
| R9e | Device 自己的页面 separate | 仍成立保留 | CI 有独立「device panel fits the window」步（ci.yml:204-210 以 panel-pages 跑 layout-gate）；Ops 工作区为门控的另一棵树（见 R11b） |
| R10a | `npm run typecheck && npm test && npm run build`；CI 只 gate typecheck+freshness，jsdom 只是本地工具非浏览器证明 | 已过时改写 | ci.yml console-web 现为：`npm ci` → typecheck → `npm test`（注释明言 **THE JSDOM SUITE IS A REQUIRED GATE**，ci.yml:288-294）→ test-guard 分类步 → freshness → `npm run gate:browser`（Playwright 真 Chromium，ci.yml:310-312）。新文改为 CI 四门齐跑、jsdom 单独不算浏览器证明。⚠ 附带发现：`docs/OPERATIONS.md` 仍写「jsdom suite is a local tool, not a required gate」，与 ci.yml 矛盾——不在本任务范围，未改，仅在此报告记录 |
| R10b | `screenshot.mjs <tag>` 截图廊 `/tmp/console-react-shot/<tag>/`（light/dark/390），要看 | 仍成立扩展保留 | `device/console/web/scripts/screenshot.mjs:37` 输出根、`:1143/:2015` 宽度集合、`:2139` 自述每页 360/390/800/1280 双主题；`docs/PRODUCT.md` rule 11 同口径；ci.yml:6-7 头部 by-eye 条（其措辞仍只提 390，较 PRODUCT 窄，新文以 PRODUCT 为准） |
| R10c | `scripts/build-web.sh --check`：committed page 为源 | 仍成立保留 | 同 R9b；另注该脚本现在先用 xtask 重建 wasm logic 再 build（`scripts/build-web.sh` 头部第 2 段） |
| R10d | `cargo test -p summrise-console` + token contract（seven sizes、one spacing、radii、dark surfaces、eleven text pairs 双主题 WCAG AA） | 部分过时改写 | 包名仍为 `summrise-console`（`device/console/Cargo.toml` name）；契约在 `device/console/tests/tokens.rs`：生成表漂移门、s5 literals、type/spacing/radii/palette 与 `every_text_pair_reads_on_the_surface_it_sits_on`（:314 起，pairs 列表现 27 项，task59 的「eleven」早已不准）。另：其头部注释仍写 seven type sizes，而 fs token 实为 8 个、尺寸列表为 12/12/12/13/14/18/28/32（:128-139，去重 6 值），PRODUCT rule 3 亦写 seven——计数已漂，新文只写「量测项」不写死数字、以测试为真源 |
| R10e | `cargo test --manifest-path device/console-logic/Cargo.toml` + `node scripts/check-console-logic.mjs`（artifact committed、未重建即红） | 部分过时改写 | 主命令已换：ci.yml:141 device job 用 `cargo run -p summrise-xtask -- console-logic`，ci.yml:138-139 cargo fmt/test console-logic；`scripts/build-web.sh` 明言 xtask 为 authoritative，node 脚本仅 cargo 不在场时的过渡 fallback。新文以 xtask 为主、node 为 fallback |
| R10f | `node scripts/layout-gate.mjs <pages-dir> <width…>`：Rust 页与 landing 每宽度、横滚即红 | 仍成立具体化保留 | ci.yml:210 panel 目录跑 390/1280；ci.yml:420 `landing/public` 跑 390/768/1280；`docs/PRODUCT.md` rule 11 同义 |
| R11a | 页面形为五目的地 Home·Capabilities·Plugins·Activity·Device | 已过时改写 | 现名：`docs/PRODUCT.md:73-93` Overview·Machines·Activity·Access·Device；代码 `device/console/web/src/Rail.tsx:5-23`（Page = home/machines/activity/access/device，PAGE_LABELS: home→Overview、device→Machine） |
| R11b | 无 status strip | 已过时（绝对表述）改写限定 | Hub shell 确无全局 strip；但门控 Ops 工作区自带状态条：`OpsStatusBar`（`device/console/web/src/OpsWorkspace.tsx:242-248` 取真实 health）、经 `opsStreamEnabled()` 门控挂载（`App.tsx` 约 :1701，`opsFlag.ts` 默认 off、仅字面 `local` 挂载）。新文写「hub 无、Ops 有自带，不推广」 |
| R11c | Rail：≥768px 200px 标签栏、640–767px 56px 图标栏、<640px 底部 tab | 已过时改写（不写数字） | 现 `device/console/web/src/app.css`：shell 网格 232px（:73）、图标栏 72px 且区间 640–1100px（:2148-2158）、<640 底部 bar 只载四 global 页（`Rail.tsx:34-54` MobileTabBar 注释）。注：`opsLayoutContract.test.tsx` 里的 200px 是 Ops body 列宽、56px 是 ops-appbar 最小高，均非 hub rail——旧数误植之源。新文只写形态与「确切宽度看 app.css、不在此复述」 |
| R11d | Device 内含 Terminal·Screen·Files·Runs·Machine 一 tab bar | 已过时改写 | 现含 Tools：`docs/PRODUCT.md:86-88` Terminal·Screen·Files·Runs·**Tools**·Machine；`Rail.tsx:18-21` DEVICE_TABS 另含 overview 落点与 memory（PRODUCT 未列 memory——代码/文档小出入，新文照实并列并注明以代码为准的部分） |
| R11e | Shell 的唯一 machine control 在所有 hub 页之上，目的地点击永不丢 machine | 已过时改写 | 现为双组：rail 内 Workspace 四页 + 独立 Selected machine 组（`Rail.tsx` Rail 组件的 rail-context 组、device 以 Machine 标签出现）；machine 持续在栏内跨目的地保留；手机底栏不含 Device、经 sidebar/drawer 到达（Rail.tsx:34-38 注释） |
| R11f | Connect 是 sheet 不是目的地 | 已被文档吸收，引用保留 | `docs/PRODUCT.md:90` 原文「Connect is a sheet, not a surface」 |
| R11g | 页内无第二 navigation rail | 仍成立改写保留 | `Rail.tsx` 单 `aria-current` 纪律（destination 与 MobileTabBar 注释，恰一处当前页）；`device/console/web/src/surface-link.ts:43`「old names are aliases, not a second navigation」；手机底栏与 drawer 同名分开命名以便测试/浏览器门寻址（Rail.tsx:36-38） |

## 新 AGENTS.md 的取舍原则（大胆清理的边界）

1. 独有且现行有效 → 全文保留并改写到现行事实：R3 语言、R5 另一端跑命令、R6 Prefer Rust（含扩展例外）、R9/R10 的 console 与页面门、R11 的页面形（现行名）。
2. 已被现 main 吸收 → 只留一行指针 + 证据路径，不复述长文，消除 task59 式双源漂移：R4/R7/R8 在 ci.yml 头部（该头部自述为 2026-11-12 删除根 AGENTS.md 时的迁入地）、R11f 在 PRODUCT.md。这样 Lead 移除 task59 后无任何规则丢失（源头都在现 main）。
3. 已过时数字/名单一律删除或改为「以代码/测试为真源」：rail 像素与断点、五目的地旧名、eleven text pairs、seven sizes 的 AGENTS 侧复述、jsdom 非门、node check-console-logic 主命令、README build map。
4. 未越界：未改 `docs/OPERATIONS.md` 的 jsdom 陈旧句、未改 PRODUCT 与 Rail 的 Memory 出入——仅记录，留待其各自 lane。

## 验证（本机实测，wt-bold-agents）

- 基线：`git rev-parse HEAD` = `3d2dbbc919b6351f4518563f7a7e16f35418c36e`，分支 `docs/agents-md-landing`。
- 新 `AGENTS.md` 对照底稿逐条核：上表每条证据路径均在该 worktree 实存并读过对应行段（PRODUCT 全文要点、ci.yml 头部+console-web/device-windows 段、Rail.tsx、app.css 相关媒体查询段、tokens.rs、login_link、build-web.sh、check.sh 头部）。
- 过时字符串回扫（对新 AGENTS.md）：`200px`、`56px`、`eleven text pairs`、旧五名 `Home · Capabilities` 应为空（见验收命令输出行）。
- task59 只读：本任务未向 `/home/zss/summrise-task59` 写入任何文件（其先存改动与任务开始时一致，未触碰）。
- 本报告同存两处便于 Lead 直接读取：本分支 `round18/cont-971672ab/bold-agents-md.md`（随 commit）与主 checkout `/home/zss/summrise-product/round18/cont-971672ab/bold-agents-md.md`（未跟踪副本，内容相同）。

验收命令（在 wt-bold-agents 执行）：

```
git log -1 --oneline; git status --porcelain
wc -l AGENTS.md round18/cont-971672ab/bold-agents-md.md
grep -nE '200px|56px|eleven text|Capabilities · Plugins|not a required gate' AGENTS.md || echo STALE-CLEAN
grep -c 'docs/PRODUCT.md\|ci.yml\|Rail.tsx' AGENTS.md
```
