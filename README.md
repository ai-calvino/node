# Calvino Node

为「共用电脑」协作空间接入自带机器。当前版本提供工作目录登记、双端风险与指纹确认、心跳与出站任务拉取执行（复用本机用户环境与已安装的 Agent CLI）、状态查询和解绑。每个「共用电脑」空间可以绑定一台机器，每个本机用户保存一个绑定，无需开放任何入站端口。「独立沙箱」空间继续由成员各自使用独立沙箱。

## 安装

登录 GitHub 后，从 [Node 构建记录](https://github.com/ai-calvino/node/actions/workflows/node.yml) 选择 main 分支上通过验证的提交，下载匹配系统的构建产物，解压外层 ZIP。这些是测试用构建，尚未完成桌面签名和公证。

- Linux x86-64 选择 `calvino-linux-x64`。执行 `tar -xzf calvino-linux-x64.tgz` 和 `install -Dm755 calvino ~/.local/bin/calvino`。确保该目录在 PATH 中。
- Windows x64 选择 `calvino-windows-x64`，把 calvino.exe 放在当前用户的固定目录中，在该目录打开 PowerShell，用 `.\calvino.exe` 替代下文的 `calvino`。
- macOS 按处理器选择 `calvino-macos-arm64` 或 `calvino-macos-x64`。解压内层 tgz 后使用 `./calvino`。如系统阻止运行，请在本机从源码构建。

## 登录并创建空间

在准备共享的工作目录中运行以下命令。Windows 使用 `.\calvino.exe login`。

```console
calvino login
```

浏览器打开后登录 Calvino，核对电脑、工作目录和指纹，确认共享风险。回到终端检查所有者账号，输入 `yes`。CLI 将创建一个「共用电脑」空间并接入本机，无需预先建空间或粘贴配对码。登录账号是唯一初始成员和空间所有者。用终端输出的成员页链接邀请信任的人。

**共用电脑没有沙箱隔离。** 受邀成员能够使用当前本机用户的环境、已登录的 CLI 和所选工作目录。工作目录是执行起点，无法限制进程访问其他文件。请只在有权共享的电脑上操作。

- `calvino login --space "设计组" --workdir ./project` 可指定空间名和工作目录。默认用电脑名生成空间名，工作目录为当前目录。
- `--no-browser` 只打印登录链接，方便在无图形界面的主机上操作。链接有效期 5 分钟，仅限本人打开，请勿转发给受邀成员。
- `--once` 在首次上线后退出。需要后台运行时，接着执行 `calvino node service install`。
- 新空间占用登录账号的创建名额。已接入的电脑用 `calvino node run` 重连。CLI 只保存机器凭据，账号登录会话留在浏览器。

## 接入已有空间

1. 在「共用电脑」空间中，由所有者或管理员打开「空间设置 → 运行环境 → 共用电脑 · 自带机器」，生成配对码。
2. 在有权管理的机器上运行网页给出的 `calvino node join --server <站点地址>`。可用 `--workdir <目录>` 指定要开放的工作目录（默认为当前目录），可追加 `--name dev-01`。命令里只填站点地址，在提示时粘贴一次性配对码。配对码有效期为 5 分钟。
3. 核对终端显示的空间、工作目录、机器指纹与无沙箱隔离风险提示。在终端输入 `yes`，再回到网页勾选风险确认并批准接入。如不匹配，取消配对。不要将配对码写入命令、日志或工单。
4. 保持进程运行。空闲时每 3 秒轮询任务并更新在线状态。按 Ctrl+C 停止，75 秒无心跳后服务显示离线。使用 `calvino node run` 重连，使用 `calvino node status` 检查状态。
5. 本机执行 `calvino node leave` 或管理员从网页解绑。离线机器在下次联系服务时清理失效身份。断网时本机无法确认服务器撤销，请在网页检查绑定状态。

## 登录后自动连接

三端都可以选择后台运行。请以绑定机器的普通用户操作，先将程序放入只有自己或系统管理员可写的固定目录。运行 `calvino --version` 查看版本和架构，`calvino node --help` 应列出 service 命令。

1. 首次接入在 login 或 join 命令末尾加 `--once`，首次心跳成功后自动退出。已接入且正在前台运行时，先按 Ctrl+C，无需重复登录。
2. 运行 `calvino node service install`，立即启动，并在当前用户下次登录时自动连接。此后可关闭终端。
3. 运行 `calvino node service status`，离线查看自启动配置和本机心跳进程（包括前台进程）。运行 `calvino node status` 查看服务端状态。进程运行中也可能暂时断网，网络恢复后会自动重试。
4. 运行 `calvino node service uninstall` 停用后台连接并保留绑定。要同时解绑，再执行 `calvino node leave`。更换程序路径或升级前，请先停用，换好文件后重新安装。

| 平台 | 当前用户的自启动位置 | 使用条件 |
| --- | --- | --- |
| Linux | `$XDG_CONFIG_HOME/systemd/user/calvino-node.service`，默认在 `~/.config` 下 | 需要 systemd 用户会话。旧版手动安装的同名服务需先禁用并移走配置 |
| macOS | `~/Library/LaunchAgents/top.calvino.node.plist` | 在已登录图形桌面的终端中安装，使用 launchd 管理 |
| Windows | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `CalvinoNode` 值 | 使用当前用户的登录启动项，卸载后后台进程在当前请求结束后退出 |

自启动记录仅包含本机程序路径、运行参数和绑定指纹，不含配对码或令牌。解绑或网页撤销后，原配置不会连接新绑定。此时仍可执行 `service uninstall` 清理配置。新绑定如需自启动，请重新安装。用户注销后是否继续运行取决于系统会话策略。

自动化可用 `calvino node status --json` 获取 `server`、`space`、`name`、`workdir`、`fingerprint`、`state` 和 `lastSeen`（Unix 毫秒或 null）。服务端明确撤销时清除本地凭据并输出 `{"state":"revoked"}`。无本地身份或网络故障时退出码非零，错误写到标准错误流。

## 共用库

[calvino_node](src/lib.rs) 提供 Machine 的 claim、activate、heartbeat、status 和 leave。CLI 负责提示与定时。规划中的 Tauri 桌面版可在 Rust 后台线程调用同一套 API，并使用同一用户的身份文件。接入确认、心跳调度和停止操作由宿主管理，客户端界面只接收脱敏状态。不要将身份文件交给 WebView。

Linux 文件位于 `~/.local/state/calvino-node/identity.json`，macOS 位于 `~/Library/Application Support/Calvino/Node/identity.json`，目录和文件权限分别为 0700、0600。Windows 使用当前用户 DPAPI，保存在 `%LOCALAPPDATA%\Calvino\Node\identity.dpapi`。请勿复制身份文件或随磁盘镜像分发。

## 从源码构建和测试

安装稳定版 Rust，在终端中运行以下命令。编译和 Rust 测试可以在本仓库独立完成，无需 Calvino 账号。

```console
git clone https://github.com/ai-calvino/node.git
cd node
cargo test --locked
cargo build --release --locked
cargo run --release --locked -- node --help
```

可执行文件位于 `target/release/calvino`，Windows 下为 `target/release/calvino.exe`。实际接入需要 Calvino 空间管理员提供配对码。发布构建仅允许连接受支持的 Calvino HTTPS 站点。

调试构建允许本机回环测试端点。若同级检出了 calvino-auth 和 sandbox 并安装其依赖，可在 `cargo build --locked` 后运行 `bun tests/login.ts` 和 `bun tests/pairing.ts`，使用真实的授权处理函数和临时内存数据验证登录建空间、邀请成员与双向解绑。

## 许可证

本仓库中的 Node CLI 和 Rust 库采用 [Apache License 2.0](LICENSE)。
