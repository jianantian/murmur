---
created: 2027-01-02
modified: 2027-01-02
author: emile & antigravity
summary: Agentic Memory & Reflection architecture unifying Timeline (Episodic Log), Spines (Structured Memory), and Review (Metacognitive Reflections) without rigid cron triggers.
---

# Agentic Memory & Reflection 架构设计

## 1. 核心心智模型

Murmur（念念）的三个一级空间不再是割裂的功能模块，而是一套**三层个人思考记忆系统（Personal Thought Memory System）**：

| 层级 | 产品入口 | 记忆角色 | 驱动方式 |
| :--- | :--- | :--- | :--- |
| **情景原文层（Episodic Log）** | **念念（Timeline）** | 原始、可溯源的经验流（文字、语音、图片 + 时间戳） | 用户零摩擦捕获 |
| **长期记忆层（Structured Memory）** | **脉络（Spines）** | Agent 从情景流中持续整理的活记忆：长期主题、立场演进、跨主线连接（严格带原文 `Evidence` 校验） | Agent 后台自主整理（增量演进；重大改名/合并/拆分保留人工 `Proposal` 确认；同时保留用户随时手动触发） |
| **元认知浮现层（Agentic Reflection）** | **回顾（Review）** | Agent 观察情景流与脉络变化后，**自主判断此刻值得回望**时浮现的短小回信与旧念共鸣 | Agent 自主决策何时浮现、何时保持沉默；**无固定闹钟、不交日报/周报作业** |

## 2. 唤醒与决策解耦（Event-Driven Wakeup）

- **静默防抖唤醒**：后台 `memory::worker` 持续观察 `fragments` 与 `memory_checkpoints`。当某账号有新记录且最近一条记录安静超过防抖窗口（默认 `MEMORY_QUIET_SECS=900`，15 分钟）后，才唤醒一次 Agent 评估；无新记录时不重复唤醒。
- **零成本快筛**：新增碎片极短且零星（例如单条 `< 12` 字符的测试/备忘）直接推进 checkpoint 并保持沉默，不消耗模型调用。
- **自主分流（Triage）**：Agent 综合「新增碎片 + 当前活跃脉络 + 距上次浮现回顾的间隔与内容」，自主决策：
  - `consolidate_spines`: 是否值得将新情景沉淀到长期脉络记忆；
  - `surface_reflection`: 是否出现真正值得向用户呈现的元认知信号（`cadence` 阶段沉淀 / `resurfacing` 旧念共鸣 / `shift` 脉络转折 / `tension` 反复悬念）。
- **防打扰冷却（Cooldown）**：两次自主浮现的回顾之间强制至少间隔 `REFLECTION_COOLDOWN_HOURS`（默认 48 小时），避免连续刷屏。

## 3. 数据模型与向后兼容

- 复用 `summaries` 表，增量扩展三个向后兼容字段：`title`、`trigger_reason`、`spine_ids`（JSONB）。
- 新增 `type = 'reflection'` 表示 Agentic Reflection；原有 `weekly` 历史记录继续可读，客户端在回顾页过滤掉旧版强制生成的 `daily` 记录，保持平滑升级。
- `spine_ids` 在落库前必须校验为账号当前可见的活跃脉络 ID，杜绝悬空引用；客户端回顾卡片可直接点击关联脉络胶囊跳入对应脉络详情。
- 新增 `memory_checkpoints` 表记录每个账号的 `last_fragment_at`、`last_checked_at` 与 `last_reflection_at`。

## 4. 客户端体验原则

- **脉络**：用户打开看到的是后台安静沉淀后的活记忆；右上角「梳理」按钮从唯一触发器降级为随时可用的主动唤醒。
- **回顾**：
  - 顶部保留安静的 **21 天思绪声纹**（空白天纯留白，不显示「0 条」与空日提示）；
  - 下方展示 Agent 自主浮现的回望卡片，带浮现缘由标签、可选衬线标题、可点击直达的关联脉络胶囊与可折叠同期原文；无内容时安静留白。
