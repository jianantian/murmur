# Murmur ASR Evaluation Framework (`asr-eval`)

面向 Murmur（念念）的跨平台语音识别评测框架（对应 `jianantian/murmur#1`），**严格按平台分开建档与统计**（优先 `ios` 与 `macos`，后续扩展 `android`），支持 **Qwen Audio 3.1 三种模式（Streaming / Message / 同步 Flash）** 以及语种、模拟历史热词（含干扰词与 OOV 留出）、上下文、近/远场、静音与噪声阈值、原生润色与中间结果开关对照。

> 个人真实录音、含原文的私有报告保存在 `debug/asr-eval/`（已 `.gitignore`）。每次评测同时输出脱敏的 `public-report.md`、`public-summary.json` 与 `experiment-config.json`，保证公开报告不含用户录音路径、原文、识别结果与私有词表。

---

## 一、基础指标与防泄露原则

| 维度 | 指标 | 说明 |
| :--- | :--- | :--- |
| **识别准确度** | `CER`（ITN 规范化）、`MER`（中英混合）、`KW Rec (InV/OOV)`、`FP Bias`、`H/T Drop` | 严格区分**词表内专名（In-Vocab）**与**陌生专名（OOV）**召回，并审计无关/近音历史热词误触发（`FP Bias`） |
| **语义保真度** | `Sem Fidelity`（默认去口癖内容词 F1；加 `--semantic-judge` 启用 LLM 盲评） | 专门衡量原生润色（`--polish true`）是否改意、漏事实或幻觉 |
| **端侧声学体检** | `Active RMS (dBFS)`、`Est. SNR (dB)`、`Clipping`、Silero VAD `Lead/Trail` | 区分 macOS / iOS 端侧采集质量与低增益/截断隐患 |
| **延迟与流式完整性** | `TTFT P50/P95`（仅最终结果模式显式标 **`N/A`**）、`Tail(Fin) P50/P95/Max`、`Worst Tail`、`Residue/Drifts` | 显式暴露 `Max` 与最慢场景归因；支持 `--repeat N` 避免小样本 `N < 20` 时 `P95 == Max` 失真 |

### 严格评测守则

1. **禁止隐式目标词泄露**：`--use-context` 仅下发固定全局上下文（或显式 `entry.context`），**绝不**将样本答案 `entry.keywords` 拼进提示词。
2. **区分生产模拟与理论上限**：
   - 生产模拟使用固定 50 词历史热词表（[history-vocab-50.json](prompts/history-vocab-50.json)），包含约 12 个复现实体 + 38 个无关/近音干扰词，同时刻意留出未见专名作为 OOV，用于同时观测 In-Vocab 增益、OOV 泛化与 `weight=5` vs `weight=50` 的误触发代价。
   - `--oracle-vocab-weight` 会把每条样本的答案关键词注入热词，报告会强制标注 **`[ORACLE]`** 警示；它仅用于测理论上限，**严禁**据此推断陌生专名或生产收益。
3. **延迟基准必须用 `--pacing 1.0` + 多轮重复**：`--pacing 2.0` 会以 2 倍速推流，导致长音频尾部堆积解码/润色队列而虚高 `Tail(Fin)`；延迟验收请固定 `--pacing 1.0 --repeat 3`。

---

## 二、快速上手

### 1. macOS 采集（直连 `galac-voice` 同款采集链）
```bash
cargo run --manifest-path tools/asr-eval/Cargo.toml -- record \
  --ids quiet_01,whisper_01,mixed_01,mixed_02,jargon_01,jargon_02,numbers_01,hold_quick_01,noise_keyboard_01,long_01 \
  --device "MacBook" --mic built-in --backend cpal
```

### 2. iOS 导入（免重命名，按录制顺序自动绑定）
```bash
cargo run --manifest-path tools/asr-eval/Cargo.toml -- import \
  --platform ios --input ~/Downloads/ios-asr \
  --order-ids quiet_01,whisper_01,mixed_01,mixed_02,jargon_01,jargon_02,numbers_01,hold_quick_01,noise_keyboard_01,long_01 \
  --device "iPhone" --mic built-in --backend ios_voice_memo
```

### 3. 一键跑无泄露对照矩阵（`suite`）
```bash
# 推荐：真实 1.0x 节奏 + 3 轮重复（N=30 稳定 P95/Max 尾包分位）
cargo run --manifest-path tools/asr-eval/Cargo.toml -- suite \
  tools/asr-eval/prompts/suite-qwen31-matrix.json \
  debug/asr-eval/datasets \
  --platform ios --pacing 1.0 --repeat 3 --semantic-judge

# 核心决策子集：对比 Streaming 基线、Message 单变量润色、50 词模拟历史热词 weight=5 vs weight=50
cargo run --manifest-path tools/asr-eval/Cargo.toml -- suite \
  tools/asr-eval/prompts/suite-qwen31-matrix.json \
  debug/asr-eval/datasets \
  --platform ios --pacing 1.0 --repeat 3 \
  --groups stream_zh_baseline,stream_zh_en,stream_zh_en_vocab5,message_final_only,message_intermediate,message_intermediate_polish,message_inter_polish_vocab5_ctx,message_inter_polish_vocab50_ctx
```

### 4. 单组参数自由组合（`run`）
```bash
# Message 中间结果 + 原生润色（无热词、无上下文，纯单变量消融）
cargo run --manifest-path tools/asr-eval/Cargo.toml -- run debug/asr-eval/datasets \
  --platform ios --mode message --language zh,en --intermediate-results true --polish true \
  --pacing 1.0 --repeat 3 --semantic-judge --name msg-polish-clean

# Message + 50 词模拟历史热词（对比 weight=5 vs weight=50 的 OOV 与 FP Bias）
cargo run --manifest-path tools/asr-eval/Cargo.toml -- run debug/asr-eval/datasets \
  --platform ios --mode message --language zh,en --intermediate-results true --polish true \
  --vocab-file tools/asr-eval/prompts/history-vocab-50.json --vocab-weight 5 --use-context \
  --pacing 1.0 --repeat 3 --name msg-history50-w5
```
