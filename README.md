# WebWrap-rust

WebWrap-rust 是一个面向 Windows 的网页打包器，可将本地网页目录、单个 HTML 文件或在线网址打包成独立的 Windows `.exe`。运行时使用系统提供的 WebView2，不会把完整浏览器引擎打进产物。

> 技术栈：Rust、Tauri 2、原生 HTML/CSS/JavaScript  
> 支持平台：Windows 10/11

![Uploading image.png…]()


## 功能

- 将本地网页目录、单个 HTML 文件或 HTTP/HTTPS 网址打包为 exe。
- 自动识别网页入口，并可设置窗口标题、尺寸、最大化、全屏和是否允许调整大小。
- 支持设置产物图标和启动图。
- 可选 ChaCha20-Poly1305 载荷加密，降低直接解包查看源码的风险。
- 运行时在内存中提供网页资源，支持 SPA 路由回退和 WebView2 用户数据持久化。
- 提供图形界面和命令行打包方式。

## 运行要求

- Windows 10 或 Windows 11
- WebView2 Runtime（Windows 11 通常已包含；程序启动时会检测并提示）
- 构建需要稳定版 Rust，以及 Visual Studio Build Tools 的 C++ 链接器

前端是静态 HTML/CSS/JavaScript，无需安装 Node.js 或执行前端构建。

## 获取源码并构建

```powershell
git clone <repository-url>
cd WebWrap-rust\src-tauri
cargo build --release
```

构建产物位于 `src-tauri\target\release\webwrap-rust.exe`。也可以在 `src-tauri` 目录运行 `cargo run --release` 启动开发版。

## 使用方法

### 图形界面

启动构建出的 exe 即可打开打包器。选择网页目录、HTML 文件或网址，按需设置窗口和外观选项，然后选择输出位置并开始打包。网页目录也支持拖入窗口；单个 HTML 文件模式适用于自包含页面。

### 命令行

在 PowerShell 中运行：

```powershell
# 打包本地网页目录
webwrap-rust.exe pack-local "D:\site\dist" --out "D:\output\myapp.exe"

# 打包单个自包含 HTML 文件
webwrap-rust.exe pack-file "D:\demo\index.html" --out "D:\output\demo.exe"

# 打包在线网址
webwrap-rust.exe pack-url "https://example.com" --out "D:\output\example.exe" --title "示例" --width 1280 --height 860

# 查看帮助或检查 WebView2
webwrap-rust.exe --help
webwrap-rust.exe --check-webview2
```

常用选项：

| 选项 | 说明 |
| --- | --- |
| `--entry <文件>` | 指定入口页；默认自动识别 |
| `--title <名称>` | 设置窗口标题及默认产物名称 |
| `--width <像素>` / `--height <像素>` | 设置窗口尺寸 |
| `--maximized` | 启动时最大化窗口 |
| `--fullscreen` | 全屏启动；与 `--maximized` 同时使用时全屏优先 |
| `--no-resizable` | 禁止调整窗口大小 |
| `--icon <文件>` | 设置 `.ico` 或 `.png` 程序图标 |
| `--splash <图片>` | 设置 PNG/JPG 启动图 |
| `--no-protect` | 关闭载荷加密 |
| `--check-webview2` | 检查本机 WebView2 Runtime 并退出 |

具体参数以 `webwrap-rust.exe --help` 输出为准。

## 项目结构

```text
.
├── src-tauri/
│   ├── Cargo.toml
│   ├── Cargo.lock
│   ├── tauri.conf.json
│   └── src/           # Rust 打包逻辑、CLI、WebView2 与运行时资源服务
└── ui/                # 打包器静态界面
```

## 载荷与安全说明

打包后的 exe 由打包器自身和追加的网页载荷组成。运行时从 exe 尾部读取配置和载荷，并在需要时解密后通过 WebView2 加载；网页资源不会作为普通文件解压到磁盘。

加密主要用于阻止直接解包和随手查看，不应视为强源码保护。解密所需信息由产物自身携带，具备逆向能力的人仍可能还原资源。需要更强保护时，应结合服务端校验、外部密钥或其他发布保护措施。

## 已知限制

- 仅支持 Windows，网页渲染依赖 WebView2 Runtime。
- 单文件模式只打包指定 HTML，不会自动收集其引用的 CSS、JavaScript、图片等文件；这类页面请使用目录模式。
- 目录模式会将目录内容打入载荷，建议只选择网页构建输出目录，避免包含开发依赖或无关文件。
- 目前一次打包一个网页项目。

## License

License 尚未指定。公开发布前请在仓库中添加适合项目的许可证文件。
