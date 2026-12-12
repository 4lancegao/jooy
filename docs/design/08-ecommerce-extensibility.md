# 08 · 电商平台可扩展架构与预留接口设计

> **设计目标**：让 Jooy 既能在 v0.1 保持通用、极简、开箱即用，又能在**不推翻任何核心数据结构与协议**的前提下，支撑后续客户直接用 Jooy 构建、调试、验收和交付**生产级电商平台**（独立站 B2C、无头电商 Headless Storefront、多商户商城、或基于 Jooy 封装垂直“AI 建站/电商 SaaS”）。

---

## 1. 电商场景对 AI App Builder 的七大结构性挑战

普通 AI 建站器只能做“单前端静态展示页”或简单 CRUD，一旦客户拿来做真实电商，会立刻撞上七堵墙：

| 电商核心诉求 | 传统单页 Builder 的瓶颈 | Jooy 在核心层预留的接口（Day-1 Seams） |
|---|---|---|
| **1. 多端多服务拓扑**（买家前台 SSR + 商家后台 Admin + 电商 API + 队列/DB） | 只能起一个 `pnpm dev` 端口和一个预览框 | `.jooy/app.toml` 原生定义 `[[services]]` 多服务拓扑、健康检查、服务间环境变量注入与多目标预览路由 |
| **2. 复杂领域模块组合**（商品 SKU/变体、购物车、库存扣减、优惠券、税费运费、多币种） | 全靠大模型临场手搓，极易算错金额（浮点数精度）或漏状态机 | **Domain Pack（领域包）+ Feature Modules（可装配模块）+ 领域 Skills/规则 + 推荐 MCP 预设** |
| **3. 支付与真实资金隔离**（Stripe / PayPal / 支付宝 / 微信支付 / Adyen） | API Key 明文散落 `.env`，Agent 容易误触生产环境或泄露私钥 | 密钥入保险箱 + `sandbox` / `live` 双环境档案 + 策略引擎区分 `X-sandbox` 与 `X-live` 强制人工审批 |
| **4. 异步支付回调（Webhooks）**（付款成功→改订单状态→减库存→发邮件） | 本地内网收不到回调，Agent 写完结账页无法自证后端回调通不通 | `jooy-preview` 内置 **Webhook 本地签名模拟器与录制器**（`webhook_trigger` 工具一键重放标准支付事件） |
| **5. 种子商品数据与回滚一致性** | 空库页面一片空白，Agent 截图看不出好坏；代码回滚后数据库表结构崩坏 | 生命周期钩子 `db_migrate` / `db_seed` / `db_snapshot` / `db_restore` + 版本表 `state_snapshot_ref` |
| **6. 电商红线安全与 SEO 验收** | 前端传价格被篡改、私钥打进前端 JS bundle、缺少商品 JSON-LD 结构化数据 | `problems_check` 可插拔检查器（密钥扫描、价格校验审计、Webhook 验签检查、SEO/OpenGraph 检查、加购结账旅程冒烟） |
| **7. 客户私有化 / 白标嵌入** | 强绑定桌面 Electron，无法嵌进企业自己的电商工作台 | Headless `jooy daemon` + 带 `workspace_scope` 的 HTTP/SSE API + 私有模板/领域包仓库配置 |

---

## 2. 核心预留契约一：多服务与生命周期清单（`.jooy/app.toml`）

在 **M1** 实现 `.jooy/app.toml` 解析器时，直接采用支持单服务简写与多服务完整形态的 schema：

```toml
schema_version = 1
id = "app_shop_01"
name = "aurora-store"
template = "nextjs-commerce"
pack = "ecommerce/medusa-nextjs"          # 可选：绑定的领域包标识
modules = ["payments/stripe", "i18n/multi-currency", "seo/json-ld"]
rules = ["AGENTS.md", ".jooy/skills/commerce-rules.md"]

# 多服务编排：支持 http 服务与无端口异步队列 worker；每个预览服务拥有独立代理端口 + 同源路径透传
[[services]]
name = "api"
kind = "http"                              # http（默认）| worker（无端口后台队列/定时任务）
cwd = "apps/commerce-api"
install = "pnpm install"
dev = "pnpm dev"
port_env = "PORT"
healthcheck = "/health"
preview_role = "api"                       # api | primary | secondary | none

[[services]]
name = "worker"
kind = "worker"                            # 处理订单超时关单、库存释放、邮件通知（进程存活即健康）
cwd = "apps/commerce-api"
dev = "pnpm worker"
depends_on = ["api"]

[[services]]
name = "storefront"
kind = "http"
cwd = "apps/storefront"
dev = "pnpm dev"
depends_on = ["api"]                       # 等 api 健康后再启动，自动注入 JOOY_SERVICE_API_URL
healthcheck = "/"
preview_role = "primary"                   # GUI 默认主预览标签（分配独立代理入口，避免 /_next 根路径冲突）
# 同源 API 与媒体存储反代规则：避免浏览器侧 CORS 及跨站 Cookie 丢失
proxy_routes = [
  { path_prefix = "/api", target_service = "api" },
  { path_prefix = "/storage", target_builtin = "object-storage" }
]

[[services]]
name = "admin"
kind = "http"
cwd = "apps/admin"
dev = "pnpm dev"
depends_on = ["api"]
healthcheck = "/login"
preview_role = "secondary"                 # GUI 顶部可一键切换「买家前台 / 商家后台」独立代理标签
proxy_routes = [
  { path_prefix = "/api", target_service = "api" },
  { path_prefix = "/storage", target_builtin = "object-storage" }
]

# 数据与状态生命周期钩子（快照统一落入 .jooy/snapshots/ 并入 .gitignore，设 LRU 上限防爆盘）
[hooks]
post_create = "pnpm db:migrate && pnpm db:seed"
db_migrate = "pnpm db:migrate"
db_seed = "pnpm db:seed --sample=fashion-20-skus"
db_snapshot = "scripts/jooy-db-snapshot.mjs"   # 使用安全在线备份（SQLite VACUUM INTO / PGlite dump），输出 snapshot_ref
db_restore = "scripts/jooy-db-restore.mjs"     # Runner 自动暂停依赖 DB 的服务 → 恢复快照与本地媒体目录 → 重启服务

# 环境变量契约：Agent 通过 env_schema 工具只能看到结构与是否已配置，看不到 secret 明文
[env.NEXT_PUBLIC_STORE_CURRENCY]
required = true
default = "USD"
public = true
description = "默认结算币种（ISO 4217）"

[env.STRIPE_SECRET_KEY]
required = true
secret = true
profiles = ["sandbox", "live"]             # 强制区分测试密钥(sk_test_*)与生产密钥(sk_live_*)
validator_prefix = { sandbox = "sk_test_", live = "sk_live_" }
description = "Stripe 服务端密钥，严禁暴露给 NEXT_PUBLIC_ 或前端代码"

[env.STRIPE_WEBHOOK_SECRET]
required = true
secret = true
profiles = ["sandbox", "live"]

# 本地 Webhook 调试端点声明
[[webhooks]]
name = "stripe"
service = "api"
path = "/webhooks/stripe"
provider = "stripe"                        # 使用内置或领域包提供的签名模拟器
events = ["checkout.session.completed", "payment_intent.succeeded", "charge.refunded"]
```

> **向后兼容简写**：普通单体前端项目的 `.jooy/app.toml` 只需 `id`、`template` 和 `[commands]`，解析器在内存中自动归一化为单个 `name = "web"` 的 `ServiceSpec`，零心智负担。

---

## 3. 核心预留契约二：Domain Pack（领域包）与 Feature Modules

将“电商建站能力”解耦为标准开源或客户私有的 **Domain Pack**（本质是一个遵循 `jooy.pack.toml` 规范的 Git 仓库或 npm/tar 归档，无需改 Jooy Rust 核心即可安装扩展）：

```mermaid
flowchart TB
  PACK["Ecommerce Domain Pack (jooy.pack.toml)"]
  PACK --> TPL["1. 参数化脚手架模板<br/>(Next.js Storefront / Medusa / Shopify Hydrogen / Payload)"]
  PACK --> MOD["2. 可插拔 Feature Modules<br/>payments-stripe · payments-alipay · auth · tax · shipping · reviews"]
  PACK --> SKILL["3. Agent 领域知识 (.jooy/skills/)<br/>金额必须用最小货币单位整数 · 幂等键 · 库存并发锁 · 服务端算价"]
  PACK --> MCP_P["4. 推荐外部 MCP 预设<br/>Stripe MCP · Shopify Dev MCP · Postgres MCP"]
  PACK --> WH["5. Webhook 标准事件夹具<br/>模拟付款成功 / 退款 / 物流变更报文与签名算法"]
  PACK --> CHK["6. 领域专属验收检查器<br/>前端私钥泄露扫描 · JSON-LD 商品结构化数据 · 结账冒烟脚本"]
```

### 3.1 常见电商技术栈选型支持矩阵（由 Domain Pack 承载）

| 路线 | 适用客户 | 架构组合 | Jooy 需要提供的底层支撑 |
|---|---|---|---|
| **A. 无头对接现有平台（最快上线）** | 已有 Shopify / Saleor / WooCommerce 后台，想用 AI 定制高转化独立站前台 | Next.js / Astro Storefront + Shopify Storefront API / Hydrogen | 多环境变量管理（Storefront Token）、预览代理、SEO/移动视口截图验收 |
| **B. 开源全栈自托管电商（完全自主）** | 需要完全掌控商品库、订单、管理后台与二开逻辑的客户 | Next.js 前台 + **Medusa.js / Vendure / PayloadCMS** + **PGlite**（开发态零依赖内嵌 Postgres，100% SQL/JSONB 方言一致）→ **Postgres**（生产态无缝切换） | 多服务编排（`storefront` + `admin` + `api` + `worker`）、`db_seed` 示例商品库、代码+DB+媒体快照回滚、Docker 部署器 |
| **C. 轻量单品/数字商品独立站** | 独立开发者、SaaS 售卖、小型品牌快闪店 | Next.js Fullstack + Drizzle（**SQLite / LibSQL** 开发态与生产态 Turso 全链路方言一致）+ Stripe Checkout / LemonSqueezy | 本地 Webhook 签名重放（`webhook_trigger`）、`sandbox`/`live` 密钥前缀防呆校验 |

> **关键开箱即用与防方言撕裂技巧**：严禁“开发态用 SQLite、上线才切 Postgres”（会导致 `JSONB`、枚举、事务锁在上线时崩坏）。路线 B 开发态直接采用 **PGlite（零外部安装的嵌入式 Postgres）**，路线 C 全程采用 **SQLite/LibSQL**；两者均在创建后自动运行 `db_seed` 写入 20 个带本地媒体图片和规格的示例商品，无需装 Docker 即可本地一秒跑起完整可加购、可模拟付款的电商全栈应用。

---

## 4. 核心预留契约三：`jooy-integrations` 可插拔 Provider Traits

在 `crates/jooy-integrations` 中定义一套面向插件化的异步 Trait（M1–M2 先落接口与 Mock，M5–M6 及社区按需扩充实现）：

```rust
// 仅示意接口形态（规划文档，暂不写业务代码）
pub trait DatabaseProvider: Send + Sync {
    fn kind(&self) -> &'static str; // "sqlite-local" | "pglite" | "postgres" | "supabase" | "neon"
    async fn provision_sandbox(&self, app: &AppSpec) -> Result<DbConnectionInfo>;
    async fn snapshot(&self, app: &AppSpec) -> Result<Option<StateSnapshotRef>>;
    async fn restore(&self, app: &AppSpec, snap: &StateSnapshotRef) -> Result<()>;
}

pub trait ObjectStorageProvider: Send + Sync {
    fn kind(&self) -> &'static str; // "local-fs-s3-mock" | "s3" | "cloudflare-r2" | "aliyun-oss"
    /// 开发态挂载到 /__jooy/storage/* 本地持久化目录（随快照回滚），生产态切换标准 S3/R2 预签名上传，避免商品图写死进 public/
    async fn endpoint_config(&self, app: &AppSpec, profile: EnvProfile) -> Result<StorageEndpointInfo>;
}

pub trait WebhookSimulator: Send + Sync {
    fn provider(&self) -> &'static str; // "stripe" | "shopify" | "paypal" | "generic-hmac"
    /// 生成带合法测试签名头（如 Stripe-Signature）的模拟回调请求并投递到本地服务
    async fn trigger(&self, target_url: &Url, event_name: &str, overrides: Value, secret: &str) -> Result<WebhookDeliveryReport>;
}

pub trait TunnelProvider: Send + Sync {
    fn kind(&self) -> &'static str; // "cloudflare-quick-tunnel" | "ngrok" | "stripe-listen"
    /// 按需为本地沙箱暴露临时公网 HTTPS 回调地址（用于对接真实第三方支付沙箱或手机扫码真机预览）
    async fn open_tunnel(&self, local_port: u16) -> Result<TunnelHandle>;
}

pub trait DeploymentProvider: Send + Sync {
    fn target(&self) -> &'static str; // "vercel" | "cloudflare" | "docker-compose" | "fly-io"
    async fn preflight_check(&self, app: &AppSpec, profile: EnvProfile) -> Result<PreflightReport>;
    async fn deploy(&self, app: &AppSpec, profile: EnvProfile) -> Result<DeploymentReceipt>;
}

pub trait CheckProvider: Send + Sync {
    fn suite_name(&self) -> &'static str; // "typecheck" | "lint" | "bundle-secrets" | "commerce-security" | "seo"
    async fn run(&self, app: &AppSpec) -> Result<Vec<DiagnosticProblem>>;
}
```

---

## 5. 电商专属质量门禁与交易旅程验收

为了防止 AI 写出“看着漂亮但一上线就赔钱或泄密”的电商代码，Jooy 的 `problems_check` 与 `preview_act` 管线支持电商验收套件：

1. **客户端包密钥泄露扫描（`bundle-secrets`）**：扫描构建产物与 `NEXT_PUBLIC_*` / `VITE_*` 引用，若发现 `sk_test_`、`sk_live_`、`whsec_`、数据库 URI 等服务端凭据进入客户端代码，直接报 `ERROR` 阻断提交与部署。
2. **环境密钥前缀防呆（`validator_prefix`）**：在 `sandbox` 模式下拒绝填入 `sk_live_*` 生产密钥，物理杜绝开发调试时误扣真钱。
3. **金额精度与防篡改黑盒对抗测试（`commerce-security`）**：静态扫描聚焦高确定性红线（禁止浮点金额运算、私钥引用），同时结合**动态黑盒对抗用例**：① 结账 API 请求故意注入篡改字段 `price: 1` / `total: 0`，断言服务端忽略或拒绝并以数据库 SKU 单价为准；② 投递伪造错误签名与过期时间戳的 Webhook，断言后端必须返回 `400/401`（防 AI 写出空壳假验签）；③ 连续两次重放同一 `event_id` 的支付成功 Webhook，断言**幂等处理**（订单不重复变更、库存只扣减 1 次）。
4. **SEO 与商品结构化数据检查（`seo`）**：抓取预览页 HTML，校验 `<title>`、OpenGraph、`<link rel="canonical">` 以及商品详情页 `application/ld+json`（Schema.org `Product` / `Offer`）。
5. **核心交易漏斗与邮件通知冒烟（`journey`）**：桌面（`1440x900`）+ 手机（`390x844`）双视口依次执行：`首页 → 商品详情页 → 选择规格并加入购物车 → 刷新页面验证购物车 Cookie/持久化不丢失 → 发起沙箱结账 → 触发模拟支付成功 Webhook → 验证订单状态变为 Paid 且本地 mail outbox 捕获到订单确认通知`（全程浏览器 console 零未捕获异常）。

---

## 6. 面向企业/SaaS 客户的白标与平台嵌入模式（含多租户安全红线）

如果下游客户希望**基于 Jooy 打造自己的“垂直电商 AI 建站平台”**（给不懂技术的商家在网页后台里生成网店）：

- **Headless 引擎直连**：运行 `jooy daemon --http 127.0.0.1:7777`，客户的后端通过统一端口下的 `/rpc`（JSON-RPC）、`/events`（SSE）或 `/mcp`（Streamable HTTP）驱动应用创建、内置 `pi` 对话、多服务预览代理、Webhook 测试与一键发布。
- **隔离边界红线（必读）**：
  - **单租户 / 企业内部多项目**：单台机器上的一个 `jooy daemon` 可签发带 `workspace_scope`、`allowed_toolsets` 与 `env_profile` 的 Scoped Bearer Token，实现项目间逻辑防呆隔离。
  - **面向外部多租户商家的公有 SaaS**：由于开发态需要运行用户项目代码（Node dev server 与构建脚本天然具备访问容器内回环网络与文件系统的能力），**严禁多个不可信商家共用同一个宿主机进程空间**！多租户 SaaS 必须采用 **“每租户/每活跃沙箱一个轻量隔离容器或 microVM（Docker / Firecracker / Kata）+ 容器内运行 Headless `jooy daemon`”** 的标准架构。
- **私有 Pack 源**：支持配置企业私有模板与领域包注册表（`~/.jooy/registries.toml`），客户可将自家品牌主题组件库、ERP/OMS 对接模块、合规支付网关封装为私有 Pack，开箱赋能给内置 `pi` 或外部编排 Agent。
