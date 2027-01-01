# 文档说明

当前有效文档均与代码就近维护，以各模块 README 为准：

- 项目总览与快速开始：[README.md](../README.md) / [README.zh-CN.md](../README.zh-CN.md)
- 研发约定与架构边界：[CLAUDE.md](../CLAUDE.md)
- 原生客户端（macOS / iOS / Android）：[native/README.md](../native/README.md)、[native/DESIGN.md](../native/DESIGN.md)
- 客户端核心库：[crates/murmur-core/README.md](../crates/murmur-core/README.md)
- 服务端与部署发版：[server/README.md](../server/README.md)
- 跨平台语音评测：[tools/asr-eval/README.md](../tools/asr-eval/README.md)

## 新增设计文档规范

如需在 `docs/` 下新增专题设计文档，统一使用日期开头：`YYYY-MM-DD-文档名.md`，头部包含 YAML 元信息：

```yaml
---
created: YYYY-MM-DD
modified: YYYY-MM-DD
author: 作者名
summary: 文档摘要（一句话描述）
---
```

模板参考 [TEMPLATE.md](TEMPLATE.md)。
