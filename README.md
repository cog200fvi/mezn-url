# mezn-url

自托管的个人 **URL 启动器**：收藏大量不同功能的网站，用标签 + 拼音搜索快速找到并打开。
不是浏览器书签归档工具——没有多用户、未读/归档、网页快照，核心就是「快速找到、快速打开」。

- **单二进制**：Rust（Axum + 内嵌 SQLite）+ 原生前端嵌入二进制，零 CDN、零外部请求、零 Node 构建；空闲内存约 10–20MB，镜像基于 scratch
- **无账户系统**：靠前置的 [Authelia](https://www.authelia.com/) 做鉴权（见下方 Caddy 示例）
- **拼音标签**：中文标签自动按拼音首字母分组（`工具`→G 组、`动画`→D 组、`@常用工具` 置顶组），不用自己加字母前缀；搜索支持拼音全拼和首字母（输 `gj` 或 `gongju` 都能找到「工具」）
- **自动抓取**：添加时自动获取标题、描述、图标；手动改过的字段以手动为准，「重新抓取」永不覆盖手动内容；图标可自己上传
- **Note 备注**：每条 URL 可加多行备注（账号提示、用途等），参与搜索，卡片网格显示摘要、详情完整显示
- 置顶、点击统计、智能排序、批量添加、JSON 导出/导入、bookmarklet、深色模式、桌面卡片网格/紧凑列表（默认列表）+ 移动端紧凑列表（只显示图标、标题与域名）

## 快速开始（Podman）

```bash
podman volume create mezn-url-data
podman run -d --name mezn-url \
  --restart unless-stopped \
  -p 127.0.0.1:3000:3000 \
  -v mezn-url-data:/data \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  ghcr.io/cog200fvi/mezn-url:latest
```

镜像支持 `linux/amd64` 与 `linux/arm64`，标签有 `latest`、`v0.2.3`、`0.2.3` 等。

> ⚠️ **端口只绑 `127.0.0.1`（或只放在反代所在的容器网络里），绝不要直接暴露到公网。**
> 本应用没有登录功能，任何能访问到端口的人都能增删你的收藏。鉴权完全靠前置的 Authelia。

用 compose 的话仓库里有现成的 [`compose.yaml`](compose.yaml)（Podman/Docker 通用）。

### Podman Quadlet 示例

`~/.config/containers/systemd/mezn-url.container`：

```ini
[Unit]
Description=mezn-url personal URL launcher
After=network-online.target

[Container]
Image=ghcr.io/cog200fvi/mezn-url:latest
ContainerName=mezn-url
PublishPort=127.0.0.1:3000:3000
Volume=mezn-url-data:/data
Environment=ALLOW_PRIVATE_FETCH=false
ReadOnly=true
DropCapability=ALL
NoNewPrivileges=true
AutoUpdate=registry

[Service]
Restart=always

[Install]
WantedBy=default.target
```

```bash
systemctl --user daemon-reload
systemctl --user start mezn-url
```

如果用绑定挂载目录代替命名卷，目录需要让容器内的 uid 10001 可写：
`podman run -v /path/to/data:/data:U ...`（`:U` 会自动调整属主），或手动 `chown 10001:10001 /path/to/data`。

## Caddy + Authelia 前置鉴权

```caddyfile
url.example.com {
    forward_auth authelia:9091 {
        uri /api/authz/forward-auth
        copy_headers Remote-User Remote-Groups Remote-Email Remote-Name
    }
    reverse_proxy 127.0.0.1:3000
}
```

把 `authelia:9091` 换成你的 Authelia 地址（同机非容器部署常用 `127.0.0.1:9091`），
`reverse_proxy` 的地址按 mezn-url 实际监听位置调整；如果 Caddy 和 mezn-url 在同一个
Podman 网络里，可以直接写容器名 `reverse_proxy mezn-url:3000`，此时 mezn-url 甚至不用发布端口。

Authelia 的 `access_control` 里给这个域名配 `policy: one_factor`（或 two_factor）即可。
容器自带健康检查（`mezn-url healthcheck` 子命令直连本机 `/healthz`），不需要为健康检查在 Authelia 开后门。

## 环境变量

| 变量 | 默认 | 说明 |
| --- | --- | --- |
| `PORT` | `3000` | 监听端口（容器内） |
| `DATA_DIR` | `/data` | 数据目录：`mezn-url.db` + `icons/` |
| `ALLOW_PRIVATE_FETCH` | `false` | 是否允许抓取内网（私有网段）URL 的标题/图标，见下方安全说明 |

## 安全模型

**鉴权**：应用内无账户/登录/会话。写操作要求自定义请求头 + Origin/Host 一致校验，
防止 Authelia 的 cookie 被跨站请求借用（CSRF）。页面 CSP 锁定 `default-src 'self'`，
用户数据一律以文本方式渲染。

**元数据抓取（SSRF 防护）**：添加 URL 时服务端会抓取标题/描述/图标，这是主要攻击面，防护包括：

- 只允许 http/https；拒绝带账号密码的 URL；`javascript:`/`data:`/`file:` 等 scheme 连保存都不允许
- 默认禁止抓取回环、链路本地、私有网段、云元数据地址（169.254.169.254、100.100.100.200、`fd00:ec2::254`）、组播与保留地址，含 IPv4-mapped IPv6、NAT64、6to4 嵌入地址的解包校验
- DNS 解析后校验全部 IP 并固定 IP 连接（防 DNS rebinding），TLS 证书仍按原主机名校验；不提供跳过 TLS 验证的选项
- 重定向最多 3 跳且每跳重新校验；总超时约 8 秒；HTML 只读前 512KB 且到 `</head>` 停，解压后同样限流；不带 cookie、不执行 JS
- 抓取并发上限 2，只在添加/手动刷新时触发，没有后台爬取

`ALLOW_PRIVATE_FETCH=true` 会放行私有网段（10/8、172.16/12、192.168/16、CGNAT、ULA），
适合收藏了内网自建服务、想自动抓其标题图标的情况；
如果服务器 DNS 用了 fake-IP 模式（Clash/Surge 等，域名解析到 198.18.x.x）也需要开启此项抓取才能工作；但回环、链路本地、云元数据地址**永远**禁止。
开启意味着：能通过 Authelia 登录并添加 URL 的人可以让服务器请求内网地址——个人使用且 Authelia 保护下风险可控，
但不要在多人共用或鉴权薄弱的环境开启。自签名证书的内网站点抓取会失败，需手动填写标题。

**图标安全**：SVG 可携带脚本，从自己域名直出等于把脚本执行权交给图标来源，所以 **SVG 一律不存不直出**
（站点只有 SVG 图标时跳过，上传 SVG 也会被拒绝）。只接受 PNG/JPEG/GIF/WebP/ICO，
验文件头魔数不信 Content-Type，解码设尺寸/像素/内存上限防解压炸弹，
统一重编码为 64×64 PNG 后以内容哈希命名存本地，以 `nosniff` + CSP sandbox 出图。
图标来源优先级：站点自身栅格 favicon → DuckDuckGo 图标服务（服务端抓取后本地缓存，
浏览器不直连；**内网/私有主机名绝不查询 DuckDuckGo**，避免泄露内网命名）→ 首字母头像。
抓取失败可自己上传图标（标记为手动，重新抓取不覆盖，可随时「恢复自动」）。

**手动优先**：标题/描述/图标分别记录来源（自动/手动）。手动改过的字段带「手动」标记，
「重新抓取」只更新自动字段；想恢复自动点字段旁的「恢复自动」。

## 使用

- **搜索**：左侧栏放大镜（或 `Ctrl/⌘ K`、`/`）唤出搜索框（回车筛选），支持拼音全拼/首字母、多关键词 AND、标签多选 OR（任一匹配）；方向键选择、回车打开、`n` 新建
- **标签**：添加时输入，空格/逗号/回车确认（中文输入法组词中回车不误触）；自动补全支持拼音；右侧按字母分组筛选；标签管理里可改名（改成已有名即合并）、删除、手动修正分组字母（多音字）
- **Bookmarklet**：菜单 → Bookmarklet，把链接拖到书签栏，任意网页一键添加
- **批量添加**：菜单 → 批量添加，每行一个 URL，逐个抓元数据，重复自动跳过
- **排序**：智能（置顶 + 最近/常用）、最近添加、最近打开、点击最多、标题拼音

## 备份

数据都在 `DATA_DIR` 一个目录里（SQLite 数据库 + 图标）。备份 = 停容器后拷走整个目录，
或用菜单里的「导出 JSON」（含图标，导入时按 URL 自动跳过已有条目）。
SQLite 开了 WAL，热拷请用 `sqlite3 mezn-url.db ".backup backup.db"` 或先停容器。

## API

REST JSON，写操作需带请求头 `x-mezn-request: 1`（visit beacon 除外）：

```
GET    /api/links?q=&tags=1,2&sort=smart&limit=60&offset=0
POST   /api/links                 创建（重复返回 409 + existing）
GET    /api/links/{id}
PUT    /api/links/{id}
DELETE /api/links/{id}
POST   /api/links/{id}/visit      记录点击
POST   /api/links/{id}/refresh    重新抓取（不覆盖手动字段）
POST   /api/links/{id}/icon       上传图标（raw body，标记手动）
DELETE /api/links/{id}/icon       恢复自动图标
POST   /api/metadata              预览抓取 {url} -> 标题/描述/icon_path
POST   /api/icons/upload          上传图标预览（raw body）
GET    /api/tags?q=               标签列表（支持拼音过滤）
PUT    /api/tags/{id}             改名/合并/分组 override
DELETE /api/tags/{id}
GET    /api/export                导出 JSON
POST   /api/import                导入 JSON
GET    /healthz                   健康检查（返回版本）
```

## 本地开发

```bash
cargo run -- --version
DATA_DIR=./data PORT=3000 cargo run
cargo test
```

前端是 `static/` 下的原生 HTML/CSS/JS，编译时嵌入二进制，改完重新编译即可。
发布：打 `v*` 标签，GitHub Actions 用原生 amd64/arm64 runner 分别构建后合并多架构 manifest 推 GHCR。

## License

[MIT](LICENSE)
