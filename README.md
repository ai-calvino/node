# Calvino Node

为协作空间接入自带机器。当前版本提供双端确认、心跳、状态查询和解绑。每个空间可以绑定一台机器，每个本机用户保存一个绑定。没有监听端口、文件同步、任务执行或远程终端。原有成员继续使用各自的沙箱。

## 安装

从 [Node 构建记录](https://github.com/ai-calvino/node/actions/workflows/node.yml) 选择 main 上通过的提交，下载匹配系统的构建产物，解压外层 ZIP。下载需要仓库读取权限。这些是测试用构建，尚未完成桌面签名和公证。也可以在本仓使用稳定版 Rust 执行 `cargo build --release --locked`。

- Linux x86-64 选择 `calvino-linux-x64`。执行 `tar -xzf calvino-linux-x64.tgz` 和 `install -Dm755 calvino ~/.local/bin/calvino`。确保该目录在 PATH 中。
- Windows x64 选择 `calvino-windows-x64`，在解压目录用 `.\calvino.exe` 替代下文的 `calvino`。
- macOS 按处理器选择 `calvino-macos-arm64` 或 `calvino-macos-x64`。解压内层 tgz 后使用 `./calvino`。如系统阻止运行，请在本机从源码构建。

## 接入与解除

1. 在已开启协作的空间中，由所有者或管理员打开「空间设置 → 运行环境 → Family · 自带机器」，生成配对码。
2. 在有权管理的机器上运行网页给出的 `calvino node join --server <站点地址>`。可追加 `--name dev-01`。命令里只填站点地址，在提示时粘贴一次性配对码。配对码有效期为 5 分钟。
3. 核对终端显示的空间和两端的机器指纹。在终端输入 `yes`，再回到网页确认接入。如不匹配，取消配对。不要将配对码写入命令、日志或工单。
4. 保持进程运行。每 25 秒发送一次心跳。按 Ctrl+C 停止，75 秒无心跳后服务显示离线。使用 `calvino node run` 重连，使用 `calvino node status` 检查状态。
5. 本机执行 `calvino node leave` 或管理员从网页解绑。离线机器在下次联系服务时清理失效身份。断网时本机无法确认服务器撤销，请在网页检查绑定状态。

Linux 可以在 join 时加 `--once`，完成首次心跳后退出。将 [用户服务](systemd/calvino-node.service) 安装到 `~/.config/systemd/user/`，执行 `systemctl --user daemon-reload` 和 `systemctl --user enable --now calvino-node.service`。停用时执行 `systemctl --user disable --now calvino-node.service`。服务生命周期遵循机器现有的用户会话策略。

## 共用库

[calvino_node](src/lib.rs) 提供 Machine 的 claim、activate、heartbeat、status 和 leave。CLI 负责提示与定时。规划中的 Tauri 桌面版可在 Rust 后台线程调用同一套 API，并使用同一用户的身份文件。接入确认、心跳调度和停止操作由宿主管理，客户端界面只接收脱敏状态。不要将身份文件交给 WebView。

Linux 文件位于 `~/.local/state/calvino-node/identity.json`，macOS 位于 `~/Library/Application Support/Calvino/Node/identity.json`，目录和文件权限分别为 0700、0600。Windows 使用当前用户 DPAPI，保存在 `%LOCALAPPDATA%\Calvino\Node\identity.dpapi`。请勿复制身份文件或随磁盘镜像分发。

原生测试运行 `cargo test --locked`。调试构建允许本机回环测试端点。若同级检出了 calvino-auth 和 sandbox 并安装其依赖，可在 `cargo build --locked` 后运行 `bun tests/pairing.ts`，使用真实的授权处理函数和临时内存数据验证双向解绑。
