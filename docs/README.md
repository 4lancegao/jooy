# Jooy 设计与规划文档索引

推荐阅读路径：
- **看产品与为什么做**：[01](./research/01-dyad-teardown.md) → [02](./research/02-landscape-and-positioning.md)
- **看技术架构与关键能力**：[03](./design/03-architecture.md) → [04](./design/04-agent-interfaces.md) → [07](./design/07-cross-platform-ootb.md) → [08](./design/08-ecommerce-extensibility.md)
- **看安全与架构取舍**：[05](./design/05-security-model.md) → [06](./design/06-decisions.md)
- **看实施计划、任务拆解、测试门禁与架构评审**：[09](./plan/09-roadmap-and-milestones.md) → [10](./plan/10-task-breakdown.md) → [11](./plan/11-test-suite.md) → [12](./plan/12-neon-review-log.md)

## 目录结构

- `research/`（调研与定位）
  - [01-dyad-teardown.md](./research/01-dyad-teardown.md) — Dyad 产品与桌面发行包架构拆解
  - [02-landscape-and-positioning.md](./research/02-landscape-and-positioning.md) — 竞品格局与 Agent-native 定位
- `design/`（系统架构与专项设计）
  - [03-architecture.md](./design/03-architecture.md) — Tauri v2 + Rust Daemon + 内置 `pi` 总体架构
  - [04-agent-interfaces.md](./design/04-agent-interfaces.md) — MCP / CLI / JSON-RPC 统一能力规范
  - [05-security-model.md](./design/05-security-model.md) — 威胁模型、分级权限与密钥隔离
  - [06-decisions.md](./design/06-decisions.md) — 14 项核心技术决策（ADR-001 ~ ADR-014）
  - [07-cross-platform-ootb.md](./design/07-cross-platform-ootb.md) — 开箱即用运行时与 macOS / Linux / Windows 三平台兼容矩阵
  - [08-ecommerce-extensibility.md](./design/08-ecommerce-extensibility.md) — 面向电商平台的预留接口与 Domain Pack 扩展架构
- `plan/`（里程碑、任务拆解与测试规范）
  - [09-roadmap-and-milestones.md](./plan/09-roadmap-and-milestones.md) — M0–M6 路线图、准出标准与风险应对
  - [10-task-breakdown.md](./plan/10-task-breakdown.md) — 62 项细粒度开发任务（WBS）
  - [11-test-suite.md](./plan/11-test-suite.md) — L1–L5 全量测试套件与裸机开箱验收规范
  - [12-neon-review-log.md](./plan/12-neon-review-log.md) — Gemini 4 Neon 跨模型架构评审与全量收敛记录

文档状态：**Accepted**（规划基线已定稿，已进入 M0 骨架与技术验证阶段）。
