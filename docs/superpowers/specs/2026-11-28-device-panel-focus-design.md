# 本地面板：AI 操作优先与 Session 工作区

日期：2026-11-28  
状态：方向已确认；实施计划待编写  
范围：`summrise-device` 的 `/panel` 本地面板；不改 Console、Activity 页面或设备协议，除非计划中明确列出第二阶段的后端扩展。

## 意图

本地面板不是机器设置页，也不是 Terminal / Browser 控制面板的集合。它首先要回答：

1. AI 正在这台机器上做什么？
2. 这一步操作发生在 Terminal、Browser 还是 Files？
3. 操作是否成功，结果和证据在哪里？
4. 这些操作属于哪个工作 Session？

当前页面把 Console、MCP、Terminal、Build、Updates、Timeline、Diagnostics 同时铺开，所有区块权重接近，Timeline 还占掉主页面大量高度。用户反馈“没有层次、看不出重点、不直观、很乱”，并明确希望像之前的设计一样：**左边是事件流，右边实时显示 AI 操作画面**。

## 目标

- 首屏主体采用 **左事件流 + 右实时操作画面**。
- AI 的 Terminal / Browser / Files 操作以自然语言显示，不要求用户理解工具 schema。
- 右侧默认跟随当前操作；用户可手动查看同一 Session 的其他操作。
- Session 是 AI 工作会话，Terminal session、Browser tab 是它下面的执行资源。
- 不同 Session 的事件和实时画面不混合。
- Connection、Build、Updates、Diagnostics 默认收起。
- 桌面与 390px 布局都保持清晰，无横向溢出。
- 所有失败、拒绝和未知结果都明确显示，不用成功文案覆盖事实。

## 非目标

- 不把本地面板变成第二个完整 Console。
- 不改设备授权、MCP 工具目录或 panel token 机制。
- 不在第一阶段假装支持所有工具的专用可视化；没有专用视图的操作先进入事件流。
- 不引入深色模式、新主题或新前端框架。
- 不部署、不升级设备、不合并 main，除非用户另行授权。

## 约束

- 页面继续由 Rust + maud 服务端渲染，样式继续使用 `summrise_ui` 的共享 token。
- `/panel` 与 `/api/panel/*` 保持 loopback-only；新增读写端点必须带 panel token，并保留现有表单语义。
- Terminal 已有实时输出链路；Browser 已有 `browser.cast` CDP screencast 能力，可复用。
- 当前工作区有无关改动；实施时不得覆盖或混入这些改动。
- Session 内容只在本机显示；不打印完整 token，不改变远程访问边界。

## 信息架构

```text
Local workspace / This machine

DEVICE RUNTIME
This machine                    [Open console] [Machine details]
Running · version · channel · pid

┌─ AI activity ────────────────┐ ┌─ Live view ──────────────────────────┐
│ Session selector             │ │ [Terminal] [Browser] [Files]   Live  │
│ Current goal                 │ │                                     │
│                              │ │ Terminal output / Browser cast /     │
│ Browser  Clicked ...  08:46  │ │ file preview or diff                │
│ Terminal Ran ...     08:45  │ │                                     │
│ Files    Wrote ...   08:44  │ │ AI is controlling this view          │
│ Files    Refused ... 08:43  │ │ Last frame / last output ...         │
└──────────────────────────────┘ └─────────────────────────────────────┘

▸ Machine details   Connection · Build · Updates · Diagnostics
```

### 左侧：AI activity

- 顶部是 Session 切换器；每个 Session 显示目标、状态、发起者和时间。
- 当前 Session 显示目标、持续时间、调用数、失败数和拒绝数。
- 事件按时间倒序，使用工具图标和自然语言句子。
- 每条事件可展开查看命令、URL、文件路径、事务或收据证据。
- 没有 Session 归属的操作进入 **Machine work**，不猜测归属。

### 右侧：Live view

- 默认启用 **Follow current operation**：当前操作是 Browser 就显示 Browser，是 Terminal 就显示 Terminal。
- 用户手动切换视图后停止自动跟随，直到重新打开 Follow。
- 同一 Session 的历史操作仍可手动查看。
- 一次只显示一个主视图，避免 Terminal、Browser、Files 同时争抢空间。

## Session 设计

### 产品定义

Session 是 AI 在一台机器上完成一个目标的工作单元。Terminal session、Browser tab、文件操作和事务都是 Session 下的资源或事件。

### Session 状态

- **Created**：已建立，尚无操作。
- **Working**：有正在执行的操作或未结束事务。
- **Idle**：Session 仍在，但当前没有操作。
- **Closed**：工作结束，事件和收据保留。
- **Failed / Refused**：是操作结果，不直接把整个 Session 标成成功或失败。
- 收据缺失时显示“结果未知”，不补造结束状态。

### Session 选择

- URL 使用 `?session=<id>`，刷新后保持当前 Session。
- 未显式选择时：优先有 open transaction 的 live Session，其次最近有调用的 live Session，再选择记录中最新的 Session。
- 未知 Session id 显示缺失状态，不静默切换到另一个 Session。

### Session 操作

- `End work session`：结束工作记录，不代表撤销已发生的操作。
- `Close terminal`：关闭 Terminal 资源。
- `Close browser tab` / `Stop browser`：管理 Browser 资源。
- 破坏性操作需要明确确认；不用一个含糊的“Stop”代替所有动作。

### 后端边界

现有 [SessionFacts / TxnFact](../../../device/device/src/panel.rs)、[事务注册表](../../../device/device/src/txns.rs) 和 [Activity Session 选择规则](../../../device/device/src/activity.rs) 可复用。

当前 Session 主要挂在 Terminal session 上。纯 Browser / Files、没有 Terminal 的 AI 工作要拥有稳定 Session，需要第二阶段增加独立的 `work_session_id`。第一阶段不通过时间窗口或 token 猜测 Session 归属；这类操作进入 Machine work，直到稳定身份存在。

## 操作可视化

| 操作 | 第一阶段右侧视图 | 事件流文案 | 结果状态 |
|---|---|---|---|
| Terminal | 实时 Terminal 输出，复用现有 stream | “Ran cargo test …” | Working / exit code / timeout |
| Browser | `browser.cast` 实时画面，约 5 fps；不可用时回退截图 | “Opened …” / “Clicked …” / “Typed …” | Loaded / failed / refused |
| Files | 文件预览或 diff；大文件只显示有界片段 | “Read …” / “Wrote …” | Done / refused / unknown |
| Runs / Forward / Monitor / Screen / State | 先进入事件流；有明确结果时显示摘要 | 自然语言动作 | Done / failed / refused |
| 未识别工具 | 只在事件流显示工具名和原始摘要 | 不编造动作含义 | Unknown |

Browser 实时画面显示地址、当前 tab、最近一帧时间和 AI 当前操作提示。Terminal 显示命令、实时输出和退出状态。Files 显示路径、变更摘要和有界预览。

## 实时数据

### 事件流

- 使用本机 loopback 的轻量 workspace 端点；浏览器每秒轮询最新 panel audit / transaction 事件。
- 首屏仍由服务端渲染；实时层按 call id 去重，只追加或更新后续事件。
- 断线时保留最后事实并显示“更新已断开”，不把旧状态说成实时。
- 事件窗口有上限；更早记录通过 Activity 查看。

### Browser

- 直接调用设备现有 Browser registry 的 list / open / navigate / close / cast 能力。
- 仅当前选中 tab 保持 cast；切换 tab 或离开页面时停止旧流。
- `browser.cast` 已有 60 秒无轮询自动停止和帧上限；面板不得绕过这些限制。
- 设备不支持 cast 时回退 `browser.screenshot`，界面明确标注较低刷新率。

### Terminal

- 复用现有 Terminal registry 和 panel terminal 流，不新建第二套会话表。
- Session 切换时只附加该 Session 拥有的 Terminal 资源。

## 视觉与交互

- 左侧事件流较窄，右侧实时画面占据主要空间。
- 当前事件使用强调色；成功、失败、拒绝使用不同状态色和文字，不只靠颜色。
- 机器状态与版本信息保持轻量，不重新变成大卡片群。
- 手机布局先显示 Live view，再显示 AI activity；两边都保持可独立滚动。
- Browser 地址栏和 Terminal 命令是证据，不是装饰；不省略关键 URL、命令或退出码。

## 分阶段实施

### 阶段 1：AI 工作区骨架

- 左事件流、右 Live view、Session 选择器。
- 复用现有 Session / transaction / audit 事实。
- Terminal 实时输出接入。
- Machine work 分组与未知状态。
- Connection / Build / Updates / Diagnostics 折叠。

### 阶段 2：Browser 实时画面

- Browser tab 列表、地址栏、打开/导航/关闭。
- `browser.cast` 实时画面与截图回退。
- AI 当前操作提示和最近帧时间。
- panel token 保护的新增 loopback 端点。

### 阶段 3：Files 与其他操作

- Files 预览 / diff。
- Runs、Forward、Monitor、Screen 等操作的事件摘要和专用轻量视图。
- 纯 Browser / Files 工作所需 `work_session_id` 协议扩展。

每个阶段独立验收；阶段 2 不依赖阶段 3，阶段 1 也不假装已有 Browser 实时视图。

## 验收标准

- 1440px 首屏能看到 Session、当前目标、最近事件和 Live view。
- Browser 视图在设备支持时显示真实 `browser.cast` 帧，不仅是静态截图。
- Terminal 视图显示实时输出和最终退出状态。
- Session 切换后，事件流与 Live view 只显示该 Session 的资源。
- 无 Session 归属的操作显示为 Machine work。
- 失败、拒绝、超时和未知结果都有明确文案。
- 390px 无横向溢出；Live view 与事件流可独立阅读。
- 现有 enrollment、terminal、事务恢复、panel token 与 loopback 测试继续通过。
- 新增实时端点具备 panel token、Origin/loopback 和错误状态测试。
- 不部署、不升级设备、不合并 main，除非用户另行授权。

## 待实施计划细化

- Session 切换器的最终文案和空状态。
- 事件流的实时传输方式与最大窗口。
- Follow current operation 的手动覆盖规则。
- Browser cast 轮询频率、失败回退和资源清理。
- Files 预览的安全边界与大小上限。
- `work_session_id` 的协议形状、兼容性和审计语义。
