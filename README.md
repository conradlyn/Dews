# Dews

一个Mac和Windows平台一致的桌面 RSS 阅读器，完全使用腾讯Workbuddy构建。AI说，技术栈是Tauri 2 + React + TypeScript + Rust。

订阅源只有本地和 Google Reader / FreshRSS 兼容协议。但因为我只用FreshRSS，本地订阅源我没测试过。

## 缘由

我从RSS2.0出现的时代开始用，至今已经用了20几年。一路用过各种桌面RSS阅读器，最怀念的还是早年Windows平台下的GreatNews。后来很喜欢Mac和iOS版本的Reeder经典版，但它有很多设计/设置很不易于理解，也不全是我想要的。此外，目前Windows平台可以找到的软件都不是我想要的，要么多了很多用不着的功能，要么界面过度简洁增加了很多无谓的操作（我只想有个美观的，三栏一起展示的RSS阅读器）。更重要的是，Windows和Mac两个平台不能有一致的体验很难受（不谈网页版，网页版最难用）。

现在，FreshRSS和AI的发展，终于让我可以造一个完全适合自己需求的软件。

这个软件全由Workbuddy制造，我没有写过也没有改过一个代码字母。包括下面的内容都是AI写的（除了括弧添加的“未测试”）。

## 下载

在 [GitHub Releases](https://github.com/conradlyn/Dews/releases) 获取最新版本（Windows 便携版 / 安装版，macOS arm64 dmg）。

## 功能

- 三栏布局：订阅源 / 文章列表 / 阅读视图；
- 多账户彼此隔离；
- FreshRSS / GReader 账户下的订阅源可编辑，保存后在下一次同步时写入服务器；
- 添加订阅时先验证订阅地址与账户连接，可选择分类；FreshRSS / GReader 账户下新增的订阅会在下次同步时写入远端服务器（含分类）；
- 图片为主的文章自动识别并以瀑布流展示，支持文章级图片开关与订阅源级「非图片订阅源」开关；
- 阅读视图内置「获取全文」；
- 正文有三个以上标题时右侧自动生成悬浮目录，可折叠、点击跳转，并随滚动高亮当前小节；
- 分栏独立字体设置、摘要行数、缩略图尺寸、正文边距/行距/段首缩进等阅读偏好；
- 本地账户订阅源分组：新建、重命名、排序、删除与归属调整；
- OPML 导入 / 导出；
- 便携模式：exe 所在目录可写（或已有 `./data`）时自动启用；也可用 `DEWS_DATA_DIR` 显式指定数据目录（没测试）；
- 应用内更新。

## 数据存放

- 自动便携模式：`./data/data.json`（元数据快照，附 `meta.log` 增量日志）、`./data/bodies/`（正文按篇分片、按需加载）与 `./data/images/`（图片按内容寻址落盘）；
- 安装模式（Windows）：`%LOCALAPPDATA%\dews\`
- 安装模式（macOS）：`~/Library/Application Support/dews/`
- 安装模式（Linux）：`$XDG_DATA_HOME/dews/`（未设置时为 `~/.local/share/dews/`）

## 许可证

[MIT + No Capture License (MITNC-1.1)](LICENSE) — 源码可用许可证，非 OSI 开源许可证。
