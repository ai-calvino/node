# Calvino 项目指引

## 编程语言规范

- 项目自有代码仅使用 Rust、Go 和 TypeScript（TS），包括业务代码、测试、构建工具和运维脚本。禁止使用 Python、JavaScript（JS）、Shell 或其他编程语言编写这些代码。
- 选型优先级为 **Rust > Go > TypeScript**。在满足目标平台要求的前提下，优先选择性能高、代码清晰易读的实现。浏览器和 Cloudflare Workers 等需要 JavaScript 运行时的场景使用 TypeScript 编写源码。
- HTML、CSS、配置文件、文档和静态资源可保留原格式。TypeScript 编译生成的 JS 和上游预编译 JS 仅作为构建产物或依赖使用，不作为项目源码提交。

## UI 视觉规范

- 设计稿、原型和前端实现均与 Aion（AionUi）工作台及 Calvino 官网保持一致。优先复用现有组件、字体、间距、圆角和图标风格。黑白灰配色可参考 `web/workbench/ink.css` 中的登录页。
- 界面以黑、白、中性灰为主，不使用蓝色或蓝紫色作为主色、强调色或交互反馈色。按钮、链接、导航选中态、开关、标签和键盘焦点框都遵循此规则。
- 浅色模式使用白色背景、近黑正文、灰色辅助文字和浅灰分隔线，主按钮用黑底白字。深色模式相应反转明暗关系。
- 用明暗对比、字重、留白和图标区分层级与状态。选中项可用灰底和加粗文字，链接可用下划线，键盘焦点使用清晰的高对比轮廓。检查悬停、选中和聚焦状态，避免组件库默认蓝色残留。

## 多端产品与 Core 边界

- 产品端为 Web、桌面端（Windows、macOS、Linux）和移动端（iPhone、iPad、Android）。机器接入 CLI 由 ai-calvino/node 维护，供空间管理员绑定与撤销 Family 机器，不提供通用聊天 CLI。现有共享空间沿用成员独立执行，禁止将个人机器自动转为共享。保留内部服务启动参数、维护工具和沙盒调用的 Agent CLI。
- 云端和本地共用 `core/crates` 的 Rust 引擎、API 类型、Agent、会话及存储逻辑。云端专用的 Podman、systemd、账号隔离和 ACP 桥接分别在 `core/host`、`core/acp` 独立构建。通用模块不得依赖云端主机配置。共享代码不代表共享凭据或数据。
- Web 工作台增强在 `web/workbench`。可复用组件与设计规范由 `ai-calvino/ui` 维护，通信与接口契约由 `ai-calvino/sdk` 维护。消费端锁定私有源码包，更新依赖时从原仓库生成，禁止手改副本。桌面优先评估 Tauri，移动端采用 Tauri 2、Rust 和 React（TypeScript），按窗口宽度适配 iPad 横竖屏和多任务分屏。
- 本地服务仅在受控环境内启动。桌面接入需校验调用方与会话，避免暴露无认证端口。移动端优先使用云端 API。未经验证不得假设本地 Core、离线同步或跨平台打包已可用。
- 架构、依赖与发布边界见 [GitOps](https://github.com/ai-calvino/gitops/blob/main/ARCHITECTURE.md)。网站部署不替换主机程序或发布客户端。
