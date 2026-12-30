# Murmur ASR Evaluation Framework (`asr-eval`)

面向 Murmur（念念）的跨平台语音识别评测框架（对应 `jianantian/murmur#1`），**严格按平台分开建档与统计**（优先 `ios` 与 `macos`，后续扩展 `android`），支持 **Qwen Audio 3.1 三种模式（Streaming / Message / 同步 Flash）** 以及语种、即时热词、上下文、近/远场、静音与噪声阈值、原生润色与中间结果开关对照。

> 个人真实录音、含原文的私有报告保存在 `debug/asr-eval/`（已 `.gitignore`）。每次评测同时输出脱敏的 `public-report.md`、`public-summary.json` 与 `experiment-config.json`，保证公开报告不含用户录音路径、原文、识别结果与私有词表。

---

## 一、基础指标体系

| 维度 | 指标 | 说明 |
| :--- | :--- | :--- |
| **识别准确度** | `CER`（ITN 规范化）、`MER`（中英混合）、`KW Recall`（专名召回）、`H/T Drop` | 区分原始转写准确度与中英混说、专有名词命中率 |
| **语义保真度** | `Sem Fidelity`（默认去口癖内容词 F1；加 `--semantic-judge` 启用 LLM 盲评） | 专门衡量原生润色（`--polish true`）是否改意、漏事实或幻觉 |
| **端侧声学体检** | `Active RMS (dBFS)`、`Est. SNR (dB)`、`Clipping`、Silero VAD `Lead/Trail` | 区分 macOS / iOS 端侧采集质量与低增益/截断隐患 |
| **延迟与流式完整性** | `TTFT P50/P95`（仅最终结果模式显式标 **`N/A`**）、`Tail(Fin) P50/P95`、`Residue/Drifts` | 验证首字/尾包延迟分位数及草稿覆盖无残留（关联 `orchest#560`） |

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

### 3. 一键跑 Qwen Audio 3.1 三模式与参数对照矩阵（`suite`）
```bash
# 跑完整 18 组对照矩阵（含 Streaming / Message / 同步 Flash、auto/zh/zh+en、热词(5/50)、上下文、近远场 VadModel、VAD 静音/噪声阈值、原生润色）
cargo run --manifest-path tools/asr-eval/Cargo.toml -- suite \
  tools/asr-eval/prompts/suite-qwen31-matrix.json \
  debug/asr-eval/datasets \
  --platform macos --pacing 2.0 --semantic-judge

# 只跑其中几组（例如对比基线、即时热词、Message 中间结果与原生润色）
cargo run --manifest-path tools/asr-eval/Cargo.toml -- suite \
  tools/asr-eval/prompts/suite-qwen31-matrix.json \
  debug/asr-eval/datasets \
  --platform macos --pacing 2.0 \
  --groups stream_zh_baseline,stream_zh_en_vocab,message_final_only,message_intermediate,message_intermediate_polish,batch_flash_zh_en
```

### 4. 单组参数自由组合（`run`）
```bash
# Message 仅最终结果模式（TTFT 显示 N/A）
cargo run --manifest-path tools/asr-eval/Cargo.toml -- run debug/asr-eval/datasets \
  --platform macos --mode message --language zh,en --intermediate-results false --polish false --name msg-final

# Message 中间结果 + 原生润色 + LLM 语义保真度评审
cargo run --manifest-path tools/asr-eval/Cargo.toml -- run debug/asr-eval/datasets \
  --platform macos --mode message --language zh,en --intermediate-results true --polish true --semantic-judge --name msg-polish

# Streaming + 即时热词 + 静音/噪声阈值
cargo run --manifest-path tools/asr-eval/Cargo.toml -- run debug/asr-eval/datasets \
  --platform macos --mode streaming --language zh,en --auto-vocab-weight 5 \
  --max-sentence-silence-ms 800 --speech-noise-threshold -0.2 --name stream-tuned
```
