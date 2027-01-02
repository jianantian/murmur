use super::*;
use crate::orchest_metrics::{
    CallSite, JsonParseOutcome, Metrics, MetricsConfig, PreStartFailure, SdkRunObservation,
    StructureOutcome,
};
#[cfg(test)]
use base64::{Engine, engine::general_purpose::STANDARD};
use galac_voice::{
    AsrError, Audio, Format,
    cloud::{
        Cloud, ContextRole, DEFAULT_BATCH_MODEL, MESSAGE_MODEL,
        RequestOptions as VoiceRequestOptions,
    },
};

const DEFAULT_STREAMING_MODEL: &str = MESSAGE_MODEL;
use orchest::{
    model::{MediaSource, ProviderRuntimeConfig, RequestOptions, StopReason, ThinkingLevel},
    run::{AgentConfig, AgentRun, RetryPolicy, RunHandle, RunInput, RunOutcome},
    tool::registry::ToolRegistry,
};
use orchest_provider::create_adapter_from_config;

// The actor can outlive the request future. Abort on timeout or client cancellation.
struct ActiveRun(Option<RunHandle>);
impl Drop for ActiveRun {
    fn drop(&mut self) {
        if let Some(handle) = &self.0 {
            handle.abort();
        }
    }
}

struct RunSpec<'a> {
    site: CallSite,
    prompt: &'a str,
    input: RunInput,
    tokens: u32,
    temperature: f32,
    retry: bool,
    record_metrics: bool,
}

#[cfg(test)]
type Mock = dyn Fn(&str, &str) -> Result<V> + Send + Sync;

pub(super) enum StreamingBackend {
    Cloud(Cloud),
    #[cfg(test)]
    Mock(Box<dyn galac_voice::AsrEngine>),
}

#[derive(Clone, Debug)]
struct AsrConfig {
    batch_model: String,
    streaming_model: String,
    language_hints: String,
    streaming_intermediate: bool,
    streaming_polish: bool,
    hotword_weight: i64,
    context_enabled: bool,
}

impl AsrConfig {
    fn from_env(env: &impl Fn(&str, &str) -> String) -> Self {
        let bool_flag = |k: &str, default: &str| {
            matches!(
                env(k, default).trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        };
        // Conservative standard weight (1..=5) until unbiased 50-term distractor/OOV eval
        // validates higher weights; operators can still configure up to 50 via env.
        let hotword_weight = env("ASR_HOTWORD_WEIGHT", "5")
            .trim()
            .parse::<i64>()
            .unwrap_or(5)
            .clamp(0, 50);
        Self {
            batch_model: env("ASR_MODEL", DEFAULT_BATCH_MODEL),
            streaming_model: env("ASR_STREAMING_MODEL", DEFAULT_STREAMING_MODEL),
            language_hints: env("ASR_LANGUAGE_HINTS", "zh,en"),
            streaming_intermediate: bool_flag("ASR_STREAMING_INTERMEDIATE", "true"),
            streaming_polish: bool_flag("ASR_STREAMING_POLISH", "false"),
            hotword_weight,
            context_enabled: bool_flag("ASR_CONTEXT_ENABLED", "true"),
        }
    }

    fn build_options(
        &self,
        cloud: &Cloud,
        hotwords: &[(String, i64)],
        context: Option<&str>,
        is_streaming: bool,
    ) -> VoiceRequestOptions {
        let mut opts = VoiceRequestOptions::new();
        let lang = self.language_hints.trim();
        if lang.eq_ignore_ascii_case("auto") || lang.is_empty() {
            opts = opts.auto_language();
        } else {
            let parts: Vec<&str> = lang
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() == 1 {
                opts = opts.language(parts[0]);
            } else if parts.len() > 1 {
                opts = opts.language_hints(parts);
            } else {
                opts = opts.auto_language();
            }
        }
        if !hotwords.is_empty() && cloud.supports_capability("vocabulary") {
            opts = opts.vocabulary(
                hotwords
                    .iter()
                    .take(50)
                    .map(|(term, weight)| (term.as_str(), *weight)),
            );
        }
        if let Some(ctx) = context.map(str::trim).filter(|s| !s.is_empty())
            && cloud.supports_capability("context")
        {
            opts = opts.context_message(ContextRole::User, ctx);
        }
        if is_streaming {
            if cloud.supports_capability("intermediate_result_enabled") {
                opts = opts.intermediate_result_enabled(self.streaming_intermediate);
            }
            if cloud.supports_capability("disfluency_removal_enabled") {
                opts = opts.disfluency_removal_enabled(self.streaming_polish);
            }
        }
        opts
    }
}

pub struct Model {
    name: String,
    key: String,
    asr_config: AsrConfig,
    pub(super) streaming: Option<StreamingBackend>,
    asr: std::result::Result<Cloud, AsrError>,
    chat_url: Option<String>,
    max: usize,
    run_timeout: Duration,
    metrics: Metrics,
    #[cfg(test)]
    pub mock: Option<Box<Mock>>,
}
/// Upload formats the SDK can express. Anything else, such as `amr`, is rejected.
pub fn audio_format(name: &str) -> Option<Format> {
    Some(
        match name
            .rsplit_once('.')
            .map(|(_, s)| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("aac") => Format::Aac,
            Some("mp3") => Format::Mp3,
            Some("wav") => Format::Wav,
            Some("opus" | "ogg") => Format::Opus,
            Some("pcm") => Format::Pcm16Le,
            Some("amr") => return None,
            _ => Format::M4a,
        },
    )
}
impl Model {
    pub fn new() -> Self {
        Self::with_settings(env)
    }

    fn with_settings(env: impl Fn(&str, &str) -> String) -> Self {
        let ws = env("DASHSCOPE_WORKSPACE_ID", "").trim().to_string();
        let host = if ws.is_empty() {
            "dashscope.aliyuncs.com".into()
        } else if ws.contains('.') {
            ws
        } else {
            format!(
                "{ws}.{}.maas.aliyuncs.com",
                env("DASHSCOPE_REGION", "cn-beijing").trim()
            )
        };
        let asr_config = AsrConfig::from_env(&env);
        let streaming = if env("ASR_STREAMING_ENABLED", "false") == "true" {
            let engine = Cloud::streaming(
                "aliyun",
                &asr_config.streaming_model,
                &env("DASHSCOPE_API_KEY", ""),
                Some(&format!("wss://{host}/api-ws/v1/inference/")),
            );
            if engine.is_err() {
                tracing::warn!("streaming_asr_unavailable_check_dashscope_config");
            }
            engine.ok().map(StreamingBackend::Cloud)
        } else {
            None
        };
        let asr = Cloud::batch(
            "aliyun",
            &asr_config.batch_model,
            &env("DASHSCOPE_API_KEY", ""),
            Some(&format!(
                "https://{host}/api/v1/services/aigc/multimodal-generation/generation"
            )),
        );
        Self {
            name: env("LLM_MODEL", "deepseek/deepseek-flash"),
            key: env("DEEPSEEK_API_KEY", ""),
            asr_config,
            streaming,
            asr,
            chat_url: None,
            max: number("SPINE_MAX_INPUT_CHARS", 100000),
            run_timeout: Duration::from_secs(90),
            metrics: Metrics::new(MetricsConfig::from_env_with(&env)),
            #[cfg(test)]
            mock: None,
        }
    }

    pub(super) fn streaming_model(&self) -> &str {
        &self.asr_config.streaming_model
    }

    pub(super) fn batch_model(&self) -> &str {
        &self.asr_config.batch_model
    }

    pub(super) fn hotword_weight(&self) -> i64 {
        self.asr_config.hotword_weight
    }

    pub(super) fn context_enabled(&self) -> bool {
        self.asr_config.context_enabled
    }

    pub(super) async fn open_stream(
        &self,
        format: Format,
        hotwords: &[(String, i64)],
        context: Option<&str>,
    ) -> std::result::Result<Box<dyn galac_voice::StreamSession>, AsrError> {
        let Some(backend) = self.streaming.as_ref() else {
            return Err(AsrError::Unavailable);
        };
        match backend {
            StreamingBackend::Cloud(cloud) => {
                let options = self
                    .asr_config
                    .build_options(cloud, hotwords, context, true);
                let mut last_err = None;
                for attempt in 0..2 {
                    match cloud.transcribe_stream(format, &options).await {
                        Ok(session) => return Ok(session),
                        Err(err)
                            if attempt == 0
                                && matches!(
                                    err,
                                    AsrError::Provider
                                        | AsrError::Timeout
                                        | AsrError::Unavailable
                                        | AsrError::SessionClosed
                                ) =>
                        {
                            tracing::warn!(error = %err, "asr_stream_upstream_start_retrying");
                            last_err = Some(err);
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                        Err(err) => return Err(err),
                    }
                }
                Err(last_err.unwrap_or(AsrError::Unavailable))
            }
            #[cfg(test)]
            StreamingBackend::Mock(engine) => {
                let request = galac_voice::StreamRequest {
                    format,
                    language: galac_voice::Language::new("zh").unwrap(),
                    policy: galac_voice::Policy::CloudOnly,
                };
                galac_voice::transcribe_stream(engine.as_ref(), request).await
            }
        }
    }

    pub(crate) fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    #[cfg(test)]
    pub(crate) fn configure_loopback(&mut self, key: &str, chat_url: String) {
        self.key = key.into();
        self.name = "deepseek/deepseek-flash".into();
        self.chat_url = Some(chat_url);
    }
    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn voice_probe(live: bool, local_url: &str) -> Self {
        if !live {
            let mut model = Self::with_settings(|_, default| default.to_owned());
            model.asr = Cloud::loopback_batch_fixture(local_url, DEFAULT_BATCH_MODEL);
            return model;
        }
        let mut settings = HashMap::new();
        if std::path::Path::new(".env").is_file() {
            for pair in dotenvy::from_path_iter(".env").expect("cannot open server/.env") {
                let Ok((key, value)) = pair else {
                    panic!("invalid server/.env")
                };
                settings.insert(key, value);
            }
        }
        // Only enable speech recognition. Never send the transcript to a second provider.
        let model = Self::with_settings(|key, default| {
            if key.starts_with("DASHSCOPE_") || key == "ASR_MODEL" {
                std::env::var(key)
                    .ok()
                    .or_else(|| settings.get(key).cloned())
                    .unwrap_or_else(|| default.into())
            } else {
                default.into()
            }
        });
        assert!(model.asr.is_ok(), "invalid cloud ASR configuration");
        model
    }

    #[cfg(test)]
    pub(super) fn voice_streaming_probe() -> Self {
        let mut settings = HashMap::new();
        if std::path::Path::new(".env").is_file() {
            for pair in dotenvy::from_path_iter(".env").expect("cannot open server/.env") {
                let Ok((key, value)) = pair else {
                    panic!("invalid server/.env")
                };
                settings.insert(key, value);
            }
        }
        let model = Self::with_settings(|key, default| match key {
            "ASR_STREAMING_ENABLED" => "true".into(),
            k if k.starts_with("DASHSCOPE_") || k.starts_with("ASR_") => std::env::var(k)
                .ok()
                .or_else(|| settings.get(k).cloned())
                .unwrap_or_else(|| default.into()),
            _ => default.into(),
        });
        assert!(
            model.streaming.is_some(),
            "invalid cloud streaming ASR configuration (set DASHSCOPE_API_KEY in server/.env)"
        );
        model
    }

    pub async fn analyze(&self, prompt: &str, user: String, retry: bool) -> Result<V> {
        self.analyze_with_images(prompt, user, &[], retry).await
    }

    pub async fn analyze_with_images(
        &self,
        prompt: &str,
        user: String,
        images: &[(String, String)],
        retry: bool,
    ) -> Result<V> {
        #[cfg(test)]
        if let Some(f) = &self.mock {
            return f(prompt, &user);
        }
        let mut input = RunInput::text(format!("{user}\n\n只返回 JSON，不要输出任何其他内容。"));
        for (media_type, data) in images {
            input = input.with_image(MediaSource::Base64 {
                media_type: media_type.clone(),
                data: data.clone(),
            });
        }
        let (raw, observation) = self
            .run_agent(RunSpec {
                site: CallSite::AnalyzeWithImages,
                prompt,
                input,
                tokens: 1024,
                temperature: 0.3,
                retry,
                record_metrics: true,
            })
            .await?;
        let text = raw.trim();
        let text = text
            .strip_prefix("```json")
            .or_else(|| text.strip_prefix("```"))
            .unwrap_or(text);
        match serde_json::from_str::<V>(text.trim_end_matches("```").trim()) {
            Ok(val) => {
                let structure = if val.is_object() {
                    StructureOutcome::Ok
                } else {
                    StructureOutcome::InvalidStructure
                };
                observation.finish_end_turn(
                    JsonParseOutcome::Ok,
                    structure,
                    structure == StructureOutcome::Ok,
                );
                Ok(val)
            }
            Err(_) => {
                observation.finish_end_turn(
                    JsonParseOutcome::InvalidJson,
                    StructureOutcome::Unassessed,
                    false,
                );
                Err(ai("AI processing failed"))
            }
        }
    }

    pub async fn structured(&self, prompt: &str, payload: &V, tokens: u32) -> Result<V> {
        self.structured_observed(prompt, payload, tokens, true)
            .await
    }

    pub(crate) async fn structured_observed(
        &self,
        prompt: &str,
        payload: &V,
        tokens: u32,
        record_metrics: bool,
    ) -> Result<V> {
        let encoded = payload.to_string();
        if prompt.chars().count() + encoded.chars().count() > self.max {
            if record_metrics {
                self.metrics
                    .record_pre_start(CallSite::Structured, PreStartFailure::InputTooLarge);
            }
            return Err(ai("本次记录量较大，暂时无法完成梳理"));
        }
        #[cfg(test)]
        if let Some(f) = &self.mock {
            return f(prompt, &encoded);
        }
        if self.key.is_empty() {
            if record_metrics {
                self.metrics
                    .record_pre_start(CallSite::Structured, PreStartFailure::ConfigMissing);
            }
            return Err(ai("主线分析的模型尚未配置"));
        }
        let (raw, observation) = self
            .run_agent(RunSpec {
                site: CallSite::Structured,
                prompt,
                input: RunInput::text(encoded),
                tokens,
                temperature: 0.1,
                retry: false,
                record_metrics,
            })
            .await
            .map_err(|_| ai("暂时无法完成梳理，请稍后重试"))?;
        match serde_json::from_str::<V>(&raw) {
            Ok(val) if val.is_object() => {
                observation.finish_end_turn(JsonParseOutcome::Ok, StructureOutcome::Ok, true);
                Ok(val)
            }
            Ok(_) => {
                observation.finish_end_turn(
                    JsonParseOutcome::Ok,
                    StructureOutcome::InvalidStructure,
                    false,
                );
                Err(ai("暂时无法完成梳理，请稍后重试"))
            }
            Err(_) => {
                observation.finish_end_turn(
                    JsonParseOutcome::InvalidJson,
                    StructureOutcome::Unassessed,
                    false,
                );
                Err(ai("暂时无法完成梳理，请稍后重试"))
            }
        }
    }

    // Fresh, tool-free run. No implicit history, shared session, or model-controlled writes.
    async fn run_agent(&self, spec: RunSpec<'_>) -> Result<(String, SdkRunObservation)> {
        let RunSpec {
            site,
            prompt,
            input,
            tokens,
            temperature,
            retry,
            record_metrics,
        } = spec;
        let fail = || ai("AI processing failed");
        if self.key.is_empty() {
            if record_metrics {
                self.metrics
                    .record_pre_start(site, PreStartFailure::ConfigMissing);
            }
            return Err(ai("DEEPSEEK_API_KEY is not configured"));
        }
        let adapter = create_adapter_from_config(ProviderRuntimeConfig {
            model: self.name.clone(),
            api_key: Some(self.key.clone()),
            api_key_env: None,
            api_url: self.chat_url.clone(),
            max_tokens: Some(tokens),
        })
        .map_err(|_| {
            if record_metrics {
                self.metrics
                    .record_pre_start(site, PreStartFailure::ConfigInvalid);
            }
            fail()
        })?;
        let mut builder = AgentConfig::builder(site.agent_entrypoint(), &self.name)
            .system_prompt(prompt)
            .max_steps(1);
        if retry {
            builder = builder.retry_policy(RetryPolicy::recommended());
        }
        let mut config = builder.build().map_err(|_| {
            if record_metrics {
                self.metrics
                    .record_pre_start(site, PreStartFailure::ConfigInvalid);
            }
            fail()
        })?;
        config.model.options = RequestOptions {
            thinking: ThinkingLevel::Off,
            temperature: Some(temperature),
            max_tokens: Some(tokens),
            ..Default::default()
        };
        let (handle, mut events) =
            AgentRun::start(config, input, adapter.into(), ToolRegistry::new());
        let mut active = ActiveRun(Some(handle));
        let mut observation = self.metrics.begin_sdk_run(site, record_metrics);
        let drained = tokio::time::timeout(self.run_timeout, async {
            while let Some(event) = events.recv().await {
                observation.observe(&event);
            }
            active.0.as_ref().expect("active handle").outcome()
        })
        .await;
        match drained {
            Err(_) => {
                observation.record_timeout();
                Err(fail())
            }
            Ok(Err(outcome_err)) => {
                observation.record_outcome_error(outcome_err);
                Err(fail())
            }
            Ok(Ok(outcome)) => {
                active.0.take();
                match outcome {
                    RunOutcome::Completed {
                        output: V::String(output),
                        stop_reason: StopReason::EndTurn,
                    } if !output.contains('\u{FFFD}') => Ok((output, observation)),
                    other => {
                        observation.record_non_success_outcome(&other);
                        Err(fail())
                    }
                }
            }
        }
    }
    #[cfg(test)]
    pub async fn transcribe(&self, bytes: &[u8], format: Format) -> Result<String> {
        self.transcribe_with_context(bytes, format, &[], None).await
    }

    pub async fn transcribe_with_context(
        &self,
        bytes: &[u8],
        format: Format,
        hotwords: &[(String, i64)],
        context: Option<&str>,
    ) -> Result<String> {
        #[cfg(test)]
        if let Some(f) = &self.mock {
            let audio = format!("data:{};base64,{}", format.mime(), STANDARD.encode(bytes));
            return Ok(string(&f("asr", &audio)?, "text").to_owned());
        }
        let fail = || detail(502, "Voice transcription failed");
        let engine = self.asr.as_ref().map_err(|_| fail())?;
        let options = self
            .asr_config
            .build_options(engine, hotwords, context, false);
        engine
            .transcribe(Audio { bytes, format }, &options)
            .await
            .map_err(|e| match e {
                AsrError::NoSpeech => detail(422, "No speech detected in audio"),
                _ => fail(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn native_orchest_structured_completion_and_dashscope() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        async fn chat(h: HeaderMap, Json(body): Json<V>) -> Response {
            assert_eq!(h["authorization"], "Bearer test-model");
            assert_eq!(body["messages"][0]["content"], "system");
            assert_eq!(body["thinking"]["type"], "disabled");
            assert_eq!(body["stream"], true);
            assert_eq!(body["messages"].as_array().unwrap().len(), 2);
            assert!(body.get("tools").is_none_or(|tools| tools == &json!([])));
            let (answer, stop) = match body["max_tokens"].as_u64().unwrap() {
                1024 => {
                    let content = &body["messages"][1]["content"];
                    if content.is_array() {
                        assert!(string(&content[0], "text").contains("附图"));
                        assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,AQID");
                    } else {
                        assert_eq!(
                            content.as_str().unwrap(),
                            "input\n\n只返回 JSON，不要输出任何其他内容。"
                        );
                        assert!(content.as_str().unwrap().contains("只返回 JSON"));
                    }
                    ("```json\n{\"summary\":\"ok\"}\n```", "stop")
                }
                7999 => ("{\"answer\":\"�\"}", "stop"),
                8000 => ("{\"operations\":[]}", "stop"),
                4000 => ("{}", "length"),
                12000 => ("[]", "stop"),
                _ => panic!(),
            };
            let chunk = json!({"choices":[{"delta":{"content":answer},"finish_reason":stop}],"usage":{"prompt_tokens":5,"completion_tokens":2}});
            (
                [(header::CONTENT_TYPE, "text/event-stream")],
                format!("data: {chunk}\n\ndata: [DONE]\n\n"),
            )
                .into_response()
        }
        async fn asr(h: HeaderMap, Json(body): Json<V>) -> Json<V> {
            assert_eq!(h["authorization"], "Bearer local-fixture");
            assert_eq!(body["model"], env("ASR_MODEL", "qwen-audio-3.1-asr-flash"));
            assert_eq!(body["parameters"]["format"], "wav");
            assert_eq!(body["parameters"]["language_hints"][0], "zh");
            assert_eq!(
                body["input"]["messages"][0]["content"][0]["input_audio"]["data"],
                "data:audio/wav;base64,AQID"
            );
            Json(json!({"output":{"text":"你好"}}))
        }
        let provider = Router::new()
            .route("/v1/chat/completions", post(chat))
            .route("/asr", post(asr));
        tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });
        let mut m = Model::new();
        m.key = "test-model".into();
        m.name = "deepseek/deepseek-flash".into();
        m.chat_url = Some(format!("{url}/v1/chat/completions"));
        m.asr = Cloud::loopback_batch_fixture(
            &format!("{url}/asr"),
            &env("ASR_MODEL", DEFAULT_BATCH_MODEL),
        );
        assert_eq!(m.transcribe(&[1, 2, 3], Format::Wav).await.unwrap(), "你好");
        assert_eq!(
            m.structured("system", &json!({}), 8000).await.unwrap()["operations"],
            json!([])
        );
        let image = m
            .analyze_with_images(
                "system",
                "附图".into(),
                &[("image/png".into(), "AQID".into())],
                false,
            )
            .await
            .unwrap();
        assert_eq!(image["summary"], "ok");
        for tokens in [4000, 7999, 12000] {
            assert!(m.structured("system", &json!({}), tokens).await.is_err());
        }
        assert_eq!(
            m.analyze("system", "input".into(), false).await.unwrap()["summary"],
            "ok"
        );
        let snap = m.metrics().snapshot();
        assert_eq!(snap["sdk"], json!([0, 11, 0]));
        assert_eq!(snap["sdk_runs"]["murmur-organizer"]["started"], 4);
        assert_eq!(snap["sdk_runs"]["murmur-organizer"]["active"], 0);
        assert_eq!(
            snap["sdk_runs"]["murmur-organizer"]["outcomes"],
            json!({
                "end_turn": {"accepted": 1, "rejected": 2},
                "truncated": {"rejected": 1}
            })
        );
        assert_eq!(snap["sdk_runs"]["murmur-library"]["started"], 2);
        assert_eq!(
            snap["sdk_runs"]["murmur-library"]["outcomes"],
            json!({"end_turn": {"accepted": 2}})
        );
        assert_eq!(
            snap["model_calls"]["structured"],
            json!({
                "pre_start": {},
                "terminal": {"ok": 3, "truncated": 1},
                "json_parse": {"ok": 2, "unassessed": 2},
                "structure_check": {"invalid_structure": 2, "ok": 1, "unassessed": 1}
            })
        );
        assert_eq!(
            snap["model_calls"]["analyze_with_images"],
            json!({
                "pre_start": {},
                "terminal": {"ok": 2},
                "json_parse": {"ok": 2},
                "structure_check": {"ok": 2}
            })
        );
    }

    #[tokio::test]
    async fn orchest_observation_covers_prestart_retry_timeout_cancel_invalid_json_and_diagnostic()
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let retry_hits = Arc::new(AtomicUsize::new(0));
        let hits = retry_hits.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let chat = move |Json(body): Json<V>| {
            let hits = hits.clone();
            async move {
                match body["max_tokens"].as_u64().unwrap() {
                    // Retry path: fail once with HTTP 500, then succeed.
                    1024 if body["messages"][1]["content"]
                        .as_str()
                        .is_some_and(|s| s.contains("RETRY_CASE")) =>
                    {
                        if hits.fetch_add(1, Ordering::SeqCst) == 0 {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({
                                    "error": {
                                        "type": "server_error",
                                        "message": "SECRET_RETRY_BODY"
                                    }
                                })),
                            )
                                .into_response();
                        }
                        let chunk = json!({"choices":[{"delta":{"content":"{\"summary\":\"ok\"}"},"finish_reason":"stop"}]});
                        (
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                        )
                            .into_response()
                    }
                    // Invalid JSON for analyze_with_images.
                    1024 => {
                        let chunk = json!({"choices":[{"delta":{"content":"not-json-SECRET_OUTPUT"},"finish_reason":"stop"}]});
                        (
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                        )
                            .into_response()
                    }
                    // Invalid JSON for structured.
                    5001 => {
                        let chunk = json!({"choices":[{"delta":{"content":"{broken-SECRET_STRUCT"},"finish_reason":"stop"}]});
                        (
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                        )
                            .into_response()
                    }
                    // HTTP 400 with Orchest diagnostic category + raw provider error text.
                    5002 => (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "error": {
                                "type": "invalid_request_error",
                                "message": "SECRET_PROVIDER_400_TEXT"
                            }
                        })),
                    )
                        .into_response(),
                    // Slow endpoint for timeout and external cancellation tests.
                    5003 => {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        StatusCode::OK.into_response()
                    }
                    _ => panic!("unexpected max_tokens"),
                }
            }
        };
        let provider = Router::new().route("/v1/chat/completions", post(chat));
        tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });

        let mut m = Model::new();
        m.name = "deepseek/deepseek-flash".into();
        m.chat_url = Some(format!("{url}/v1/chat/completions"));
        m.max = 64;

        // Pre-start failures: missing key and oversized input must not increment SDK started runs.
        m.key.clear();
        assert!(m.structured("sys", &json!({"k":"v"}), 5001).await.is_err());
        assert!(m.analyze("sys", "note".into(), false).await.is_err());
        m.key = "SECRET_API_KEY_VALUE".into();
        assert!(
            m.structured("sys", &json!({"big": "x".repeat(100)}), 5001)
                .await
                .is_err()
        );
        assert_eq!(m.metrics().snapshot()["sdk_runs"], json!({}));

        // Retry path: 1 SDK root run, >=1 model retry.
        let ok = m
            .analyze(
                "SECRET_SYSTEM_PROMPT",
                "RETRY_CASE SECRET_USER_NOTE".into(),
                true,
            )
            .await
            .unwrap();
        assert_eq!(ok["summary"], "ok");
        assert!(retry_hits.load(Ordering::SeqCst) >= 2);

        // Invalid JSON in both analyze_with_images and structured.
        assert!(
            m.analyze("SECRET_SYSTEM_PROMPT", "bad-json".into(), false)
                .await
                .is_err()
        );
        assert!(m.structured("sys", &json!({}), 5001).await.is_err());

        // HTTP failure with diagnostic classification only.
        assert!(m.structured("sys", &json!({}), 5002).await.is_err());

        // Timeout path (shortened timeout for fast deterministic test).
        m.run_timeout = Duration::from_millis(80);
        assert!(m.structured("sys", &json!({}), 5003).await.is_err());

        // External future cancellation (drop while in flight).
        m.run_timeout = Duration::from_secs(5);
        let m = Arc::new(m);
        let m_cancel = m.clone();
        let task = tokio::spawn(async move { m_cancel.structured("sys", &json!({}), 5003).await });
        tokio::time::sleep(Duration::from_millis(40)).await;
        task.abort();
        let _ = task.await;

        let snap = m.metrics().snapshot();
        // Library entrypoint: 2 started (1 retry-succeeded + 1 invalid JSON), 1 pre-start config_missing.
        assert_eq!(snap["sdk_runs"]["murmur-library"]["started"], 2);
        assert_eq!(snap["sdk_runs"]["murmur-library"]["active"], 0);
        assert!(
            snap["sdk_runs"]["murmur-library"]["events"]["model_retries"]
                .as_u64()
                .unwrap()
                >= 1
        );
        assert_eq!(
            snap["model_calls"]["analyze_with_images"]["pre_start"]["config_missing"],
            1
        );
        assert_eq!(
            snap["model_calls"]["analyze_with_images"]["json_parse"]["invalid_json"],
            1
        );

        // Organizer entrypoint: 4 started (invalid_json, http 400, timeout, cancel); 2 pre-start failures.
        // Chat Completions returns no structured diagnostic on HTTP 400 -> recorded as "unknown"
        // without parsing raw provider error text.
        assert_eq!(snap["sdk_runs"]["murmur-organizer"]["started"], 4);
        assert_eq!(snap["sdk_runs"]["murmur-organizer"]["active"], 0);
        assert_eq!(
            snap["sdk_runs"]["murmur-organizer"]["outcomes"]["failed"]["unassessed"],
            1
        );
        assert_eq!(
            snap["sdk_runs"]["murmur-organizer"]["diagnostics"]["unknown"],
            1
        );
        assert_eq!(
            snap["model_calls"]["structured"]["pre_start"],
            json!({"config_missing": 1, "input_too_large": 1})
        );
        assert_eq!(
            snap["model_calls"]["structured"]["terminal"],
            json!({"cancelled": 1, "failed": 1, "ok": 1, "timeout": 1})
        );
        assert_eq!(
            snap["model_calls"]["structured"]["json_parse"],
            json!({"invalid_json": 1, "unassessed": 3})
        );

        let serialized = snap.to_string();
        for secret in [
            "SECRET_API_KEY_VALUE",
            "SECRET_SYSTEM_PROMPT",
            "SECRET_USER_NOTE",
            "SECRET_RETRY_BODY",
            "SECRET_OUTPUT",
            "SECRET_STRUCT",
            "SECRET_PROVIDER_400_TEXT",
        ] {
            assert!(!serialized.contains(secret), "metrics leaked {secret}");
        }
    }
}

#[test]
fn streaming_engine_requires_opt_in_and_accepts_the_configured_default() {
    let settings = |enabled: &str, model_override: Option<&str>| {
        Model::with_settings(|key, default| match key {
            "ASR_STREAMING_ENABLED" => enabled.into(),
            "DASHSCOPE_API_KEY" => "local-fixture".into(),
            "ASR_STREAMING_MODEL" => {
                assert_eq!(default, "qwen-audio-3.1-asr-flash-message");
                model_override.unwrap_or(default).to_owned()
            }
            _ => default.to_owned(),
        })
    };
    assert!(settings("false", None).streaming.is_none());
    let enabled = settings("true", None);
    assert!(enabled.streaming.is_some());
    assert_eq!(
        enabled.streaming_model(),
        "qwen-audio-3.1-asr-flash-message"
    );
    assert_eq!(enabled.hotword_weight(), 5);

    let stream_opt_in = settings("true", Some("qwen-audio-3.1-asr-flash-streaming"));
    assert!(stream_opt_in.streaming.is_some());
    assert_eq!(
        stream_opt_in.streaming_model(),
        "qwen-audio-3.1-asr-flash-streaming"
    );
}

#[test]
fn asr_options_gate_message_capabilities_and_redact_private_fields() {
    let hotwords = vec![("Murmur".to_owned(), 5), ("Orchest".to_owned(), 5)];
    let default_cfg = AsrConfig::from_env(&|_, d| d.to_owned());
    let msg_cloud = Cloud::streaming(
        "aliyun",
        "qwen-audio-3.1-asr-flash-message",
        "local-fixture",
        None,
    )
    .unwrap();
    let default_msg_opts =
        default_cfg.build_options(&msg_cloud, &hotwords, Some("PRIVATE_CTX"), true);
    let default_msg_dbg = format!("{default_msg_opts:?}");
    assert!(default_msg_dbg.contains("intermediate_result_enabled: Some(true)"));
    assert!(default_msg_dbg.contains("disfluency_removal_enabled: Some(false)"));
    assert!(default_msg_dbg.contains("vocabulary_count: 2"));
    assert!(default_msg_dbg.contains("context_count: 1"));
    assert!(!default_msg_dbg.contains("PRIVATE_CTX"));
    assert!(!default_msg_dbg.contains("Murmur"));

    let polish_cfg = AsrConfig::from_env(&|k, d| match k {
        "ASR_STREAMING_POLISH" => "true".into(),
        _ => d.to_owned(),
    });
    let polish_msg_opts =
        polish_cfg.build_options(&msg_cloud, &hotwords, Some("PRIVATE_CTX"), true);
    let polish_msg_dbg = format!("{polish_msg_opts:?}");
    assert!(polish_msg_dbg.contains("disfluency_removal_enabled: Some(true)"));

    // Standard streaming model must omit message-only flags automatically even when polish is enabled.
    let stream_cloud = Cloud::streaming(
        "aliyun",
        "qwen-audio-3.1-asr-flash-streaming",
        "local-fixture",
        None,
    )
    .unwrap();
    let stream_opts = polish_cfg.build_options(&stream_cloud, &hotwords, Some("PRIVATE_CTX"), true);
    let stream_dbg = format!("{stream_opts:?}");
    assert!(stream_dbg.contains("intermediate_result_enabled: None"));
    assert!(stream_dbg.contains("disfluency_removal_enabled: None"));
    assert!(stream_dbg.contains("vocabulary_count: 2"));
}
