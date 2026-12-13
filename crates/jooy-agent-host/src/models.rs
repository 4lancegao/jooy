//! Open Model Discovery & Provider Registry (`M3-T05` / `TS-INT-11`):
//! - 20+ cloud BYOK providers integrated with `SecretStore` & standard environment variables.
//! - Fast parallel loopback auto-discovery for **Ollama (`11434`)**, **LM Studio (`1234`)**,
//!   and **vLLM / llama.cpp / OpenAI-compatible** servers (`JOOY_OPENAI_COMPAT_URL` / `8000` / `8080`).
//! - Subscription / OAuth session detection from `~/.jooy/pi/auth.json` & `~/.pi/agent/auth.json`.
//! - Automatic `~/.jooy/pi/models.json` generation so `pi --mode rpc` can immediately target
//!   any discovered local or custom OpenAI-compatible model with zero manual configuration.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use jooy_runtime::secrets::SecretStore;
use jooy_types::ModelInfoWire;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub struct CloudProviderSpec {
    pub provider_id: &'static str,
    pub display_provider: &'static str,
    pub env_key: &'static str,
    pub default_model_id: &'static str,
    pub default_model_name: &'static str,
    /// Optional custom OpenAI-compatible base URL for providers not built directly into `pi`.
    pub custom_openai_base_url: Option<&'static str>,
}

/// 20+ cloud BYOK providers open to all users (`M3-T05`).
pub const CLOUD_PROVIDER_CATALOG: &[CloudProviderSpec] = &[
    CloudProviderSpec {
        provider_id: "anthropic",
        display_provider: "Anthropic",
        env_key: "ANTHROPIC_API_KEY",
        default_model_id: "claude-sonnet-4-20250514",
        default_model_name: "Claude Sonnet 4",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "openai",
        display_provider: "OpenAI",
        env_key: "OPENAI_API_KEY",
        default_model_id: "gpt-4.1",
        default_model_name: "GPT-4.1",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "google",
        display_provider: "Google Gemini",
        env_key: "GEMINI_API_KEY",
        default_model_id: "gemini-2.5-pro",
        default_model_name: "Gemini 2.5 Pro",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "openrouter",
        display_provider: "OpenRouter",
        env_key: "OPENROUTER_API_KEY",
        default_model_id: "anthropic/claude-sonnet-4",
        default_model_name: "OpenRouter · Claude Sonnet 4",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "deepseek",
        display_provider: "DeepSeek",
        env_key: "DEEPSEEK_API_KEY",
        default_model_id: "deepseek-chat",
        default_model_name: "DeepSeek V3 / R1",
        custom_openai_base_url: Some("https://api.deepseek.com/v1"),
    },
    CloudProviderSpec {
        provider_id: "groq",
        display_provider: "Groq",
        env_key: "GROQ_API_KEY",
        default_model_id: "llama-3.3-70b-versatile",
        default_model_name: "Llama 3.3 70B (Groq)",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "xai",
        display_provider: "xAI",
        env_key: "XAI_API_KEY",
        default_model_id: "grok-3",
        default_model_name: "Grok 3",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "mistral",
        display_provider: "Mistral",
        env_key: "MISTRAL_API_KEY",
        default_model_id: "codestral-latest",
        default_model_name: "Codestral",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "together",
        display_provider: "Together AI",
        env_key: "TOGETHER_API_KEY",
        default_model_id: "Qwen/Qwen2.5-Coder-32B-Instruct",
        default_model_name: "Qwen 2.5 Coder 32B (Together)",
        custom_openai_base_url: Some("https://api.together.xyz/v1"),
    },
    CloudProviderSpec {
        provider_id: "fireworks",
        display_provider: "Fireworks AI",
        env_key: "FIREWORKS_API_KEY",
        default_model_id: "accounts/fireworks/models/deepseek-v3",
        default_model_name: "DeepSeek V3 (Fireworks)",
        custom_openai_base_url: Some("https://api.fireworks.ai/inference/v1"),
    },
    CloudProviderSpec {
        provider_id: "cerebras",
        display_provider: "Cerebras",
        env_key: "CEREBRAS_API_KEY",
        default_model_id: "llama-3.3-70b",
        default_model_name: "Llama 3.3 70B (Cerebras)",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "cohere",
        display_provider: "Cohere",
        env_key: "COHERE_API_KEY",
        default_model_id: "command-a-03-2025",
        default_model_name: "Command A",
        custom_openai_base_url: Some("https://api.cohere.ai/compatibility/v1"),
    },
    CloudProviderSpec {
        provider_id: "perplexity",
        display_provider: "Perplexity",
        env_key: "PERPLEXITY_API_KEY",
        default_model_id: "sonar-pro",
        default_model_name: "Sonar Pro",
        custom_openai_base_url: Some("https://api.perplexity.ai"),
    },
    CloudProviderSpec {
        provider_id: "siliconflow",
        display_provider: "SiliconFlow",
        env_key: "SILICONFLOW_API_KEY",
        default_model_id: "Qwen/Qwen2.5-Coder-32B-Instruct",
        default_model_name: "Qwen 2.5 Coder 32B (SiliconFlow)",
        custom_openai_base_url: Some("https://api.siliconflow.cn/v1"),
    },
    CloudProviderSpec {
        provider_id: "dashscope",
        display_provider: "Alibaba DashScope (Qwen)",
        env_key: "DASHSCOPE_API_KEY",
        default_model_id: "qwen-coder-plus",
        default_model_name: "Qwen Coder Plus",
        custom_openai_base_url: Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
    },
    CloudProviderSpec {
        provider_id: "zai",
        display_provider: "Z.ai (GLM)",
        env_key: "ZAI_API_KEY",
        default_model_id: "glm-4.5",
        default_model_name: "GLM-4.5",
        custom_openai_base_url: Some("https://open.bigmodel.cn/api/paas/v4"),
    },
    CloudProviderSpec {
        provider_id: "moonshot",
        display_provider: "Moonshot (Kimi)",
        env_key: "MOONSHOT_API_KEY",
        default_model_id: "kimi-k2-0711-preview",
        default_model_name: "Kimi K2",
        custom_openai_base_url: Some("https://api.moonshot.cn/v1"),
    },
    CloudProviderSpec {
        provider_id: "minimax",
        display_provider: "MiniMax",
        env_key: "MINIMAX_API_KEY",
        default_model_id: "MiniMax-M1",
        default_model_name: "MiniMax M1",
        custom_openai_base_url: Some("https://api.minimax.chat/v1"),
    },
    CloudProviderSpec {
        provider_id: "bedrock",
        display_provider: "Amazon Bedrock",
        env_key: "AWS_ACCESS_KEY_ID",
        default_model_id: "us.anthropic.claude-sonnet-4-20250514-v1:0",
        default_model_name: "Bedrock · Claude Sonnet 4",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "azure-openai",
        display_provider: "Azure OpenAI",
        env_key: "AZURE_OPENAI_API_KEY",
        default_model_id: "gpt-4.1",
        default_model_name: "Azure · GPT-4.1",
        custom_openai_base_url: None,
    },
    CloudProviderSpec {
        provider_id: "vercel-ai-gateway",
        display_provider: "Vercel AI Gateway",
        env_key: "AI_GATEWAY_API_KEY",
        default_model_id: "anthropic/claude-sonnet-4",
        default_model_name: "Vercel AI Gateway · Claude Sonnet 4",
        custom_openai_base_url: Some("https://ai-gateway.vercel.sh/v1"),
    },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredLocalProvider {
    pub provider_id: String,
    pub display_name: String,
    pub openai_base_url: String,
    pub model_ids: Vec<String>,
}

/// Stores a BYOK provider API key in Jooy's `SecretStore`.
pub fn store_provider_api_key(
    secrets: &SecretStore,
    provider_id: &str,
    api_key: &str,
) -> Result<()> {
    secrets.set("provider", provider_id, api_key)
}

/// Resolves all configured cloud BYOK keys (`ENV_VAR -> secret_value`) to inject into `pi`'s child env.
pub fn collect_provider_env_vars(secrets: &SecretStore) -> HashMap<String, String> {
    let mut env_map = HashMap::new();
    for spec in CLOUD_PROVIDER_CATALOG {
        if let Ok(val) = std::env::var(spec.env_key)
            && !val.trim().is_empty()
        {
            env_map.insert(spec.env_key.to_owned(), val);
            continue;
        }
        if let Ok(Some(stored)) = secrets.get("provider", spec.provider_id)
            && !stored.trim().is_empty()
        {
            env_map.insert(spec.env_key.to_owned(), stored);
        }
    }
    env_map
}

fn detect_pi_subscription_providers(agent_dir: &Path) -> Vec<String> {
    let mut authed = Vec::new();
    let mut auth_files = vec![agent_dir.join("auth.json")];
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        auth_files.push(
            std::path::PathBuf::from(home)
                .join(".pi")
                .join("agent")
                .join("auth.json"),
        );
    }
    for file in auth_files {
        if let Ok(raw) = std::fs::read_to_string(&file)
            && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw)
        {
            for k in map.keys() {
                if !authed.contains(k) {
                    authed.push(k.clone());
                }
            }
        }
    }
    authed
}

async fn probe_ollama_endpoint(
    client: &reqwest::Client,
    base_url: &str,
) -> Option<DiscoveredLocalProvider> {
    let trimmed = base_url.trim_end_matches('/');
    let tags_url = format!("{trimmed}/api/tags");
    let resp = tokio::time::timeout(Duration::from_millis(350), client.get(&tags_url).send())
        .await
        .ok()?
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Value = resp.json().await.ok()?;
    let mut model_ids: Vec<String> = body
        .get("models")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    m.get("name")
                        .or_else(|| m.get("model"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default();
    if model_ids.is_empty() {
        // Ollama daemon is online even if no model has been pulled yet; surface a clear entry.
        model_ids.push("qwen2.5-coder:14b".to_owned());
    }
    Some(DiscoveredLocalProvider {
        provider_id: "ollama".to_owned(),
        display_name: "Ollama (Local)".to_owned(),
        openai_base_url: format!("{trimmed}/v1"),
        model_ids,
    })
}

async fn probe_openai_compat_endpoint(
    client: &reqwest::Client,
    provider_id: &str,
    display_name: &str,
    base_v1_url: &str,
) -> Option<DiscoveredLocalProvider> {
    let trimmed = base_v1_url.trim_end_matches('/');
    let v1_base = if trimmed.ends_with("/v1") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/v1")
    };
    let models_url = format!("{v1_base}/models");
    let resp = tokio::time::timeout(Duration::from_millis(350), client.get(&models_url).send())
        .await
        .ok()?
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Value = resp.json().await.ok()?;
    let model_ids: Vec<String> = body
        .get("data")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if model_ids.is_empty() {
        return None;
    }
    Some(DiscoveredLocalProvider {
        provider_id: provider_id.to_owned(),
        display_name: display_name.to_owned(),
        openai_base_url: v1_base,
        model_ids,
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalEndpointsConfig {
    pub ollama_url: Option<String>,
    pub lmstudio_url: Option<String>,
    pub openai_compat_url: Option<String>,
    #[serde(default)]
    pub enable_test_probe: bool,
}

pub fn load_local_endpoints_config(agent_dir: &Path) -> LocalEndpointsConfig {
    let path = agent_dir.join("endpoints.json");
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(cfg) = serde_json::from_str::<LocalEndpointsConfig>(&raw)
    {
        return cfg;
    }
    LocalEndpointsConfig::default()
}

/// Probes local loopback model servers (`Ollama 11434`, `LM Studio 1234`, `vLLM 8000`, `llama.cpp 8080`,
/// plus `<agent_dir>/endpoints.json` or `JOOY_OLLAMA_URL` / `JOOY_LMSTUDIO_URL` / `JOOY_OPENAI_COMPAT_URL`)
/// in parallel within `< 350ms` (`M3-T05` / `TS-INT-11`).
pub async fn discover_local_providers(agent_dir: &Path) -> Vec<DiscoveredLocalProvider> {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_millis(350))
        .build()
    else {
        return Vec::new();
    };

    let file_cfg = load_local_endpoints_config(agent_dir);
    let ollama_url = file_cfg
        .ollama_url
        .or_else(|| std::env::var("JOOY_OLLAMA_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:11434".to_owned());
    let lmstudio_url = file_cfg
        .lmstudio_url
        .or_else(|| std::env::var("JOOY_LMSTUDIO_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:1234/v1".to_owned());
    let custom_compat = file_cfg
        .openai_compat_url
        .or_else(|| std::env::var("JOOY_OPENAI_COMPAT_URL").ok());

    let (ollama_res, lm_res, vllm_res, llamacpp_res, custom_res) = tokio::join!(
        probe_ollama_endpoint(&client, &ollama_url),
        probe_openai_compat_endpoint(&client, "lmstudio", "LM Studio (Local)", &lmstudio_url),
        probe_openai_compat_endpoint(&client, "vllm", "vLLM (Local)", "http://127.0.0.1:8000/v1"),
        probe_openai_compat_endpoint(
            &client,
            "llamacpp",
            "llama.cpp (Local)",
            "http://127.0.0.1:8080/v1"
        ),
        async {
            if let Some(ref url) = custom_compat
                && !url.trim().is_empty()
            {
                probe_openai_compat_endpoint(
                    &client,
                    "openai-compat",
                    "OpenAI-Compatible Local",
                    url,
                )
                .await
            } else {
                None
            }
        }
    );

    [custom_res, ollama_res, lm_res, vllm_res, llamacpp_res]
        .into_iter()
        .flatten()
        .collect()
}

/// Synchronizes discovered local providers and custom OpenAI-compatible BYOK providers into
/// `$JOOY_HOME/pi/models.json` so `pi --mode rpc` can select them natively (`M3-T05`).
pub fn sync_pi_models_json(
    agent_dir: &Path,
    local_providers: &[DiscoveredLocalProvider],
    configured_env: &HashMap<String, String>,
) -> Result<()> {
    let models_path = agent_dir.join("models.json");
    let mut providers_obj: BTreeMap<String, Value> = if models_path.is_file() {
        let raw = std::fs::read_to_string(&models_path).unwrap_or_default();
        serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.get("providers").cloned())
            .and_then(|p| serde_json::from_value(p).ok())
            .unwrap_or_default()
    } else {
        BTreeMap::new()
    };

    for lp in local_providers {
        let model_entries: Vec<Value> = lp
            .model_ids
            .iter()
            .map(|id| {
                json!({
                    "id": id,
                    "name": format!("{} · {}", lp.display_name, id),
                    "contextWindow": 128000,
                    "maxTokens": 8192,
                    "cost": { "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0 }
                })
            })
            .collect();
        providers_obj.insert(
            lp.provider_id.clone(),
            json!({
                "name": lp.display_name,
                "baseUrl": lp.openai_base_url,
                "apiKey": "local-no-key-required",
                "authHeader": true,
                "api": "openai-completions",
                "compat": {
                    "supportsDeveloperRole": false,
                    "supportsStore": false,
                    "supportsUsageInStreaming": false
                },
                "models": model_entries
            }),
        );
    }

    for spec in CLOUD_PROVIDER_CATALOG {
        if let Some(base_url) = spec.custom_openai_base_url
            && configured_env.contains_key(spec.env_key)
        {
            providers_obj.insert(
                spec.provider_id.to_owned(),
                json!({
                    "name": spec.display_provider,
                    "baseUrl": base_url,
                    "apiKey": format!("${}", spec.env_key),
                    "authHeader": true,
                    "api": "openai-completions",
                    "models": [{
                        "id": spec.default_model_id,
                        "name": spec.default_model_name,
                        "contextWindow": 128000,
                        "maxTokens": 16384,
                        "cost": { "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0 }
                    }]
                }),
            );
        }
    }

    let doc = json!({
        "$schema": "https://pi.dev/schemas/models.schema.json",
        "providers": providers_obj,
    });
    std::fs::write(&models_path, serde_json::to_vec_pretty(&doc)?)?;
    Ok(())
}

/// Builds the full `models.list` catalog combining live local models, `pi` OAuth subscriptions,
/// and all 20+ BYOK cloud providers (`M3-T05`).
pub async fn build_models_catalog(
    agent_dir: &Path,
    secrets: &SecretStore,
) -> Result<Vec<ModelInfoWire>> {
    let configured_env = collect_provider_env_vars(secrets);
    let local_providers = discover_local_providers(agent_dir).await;
    let _ = sync_pi_models_json(agent_dir, &local_providers, &configured_env);
    let subscriptions = detect_pi_subscription_providers(agent_dir);

    let mut models = Vec::new();

    // 1. Online local models first (zero-key out-of-the-box experience!)
    for lp in &local_providers {
        for model_id in &lp.model_ids {
            models.push(ModelInfoWire {
                id: model_id.clone(),
                provider: lp.provider_id.clone(),
                display_name: format!("{} · {}", lp.display_name, model_id),
                source: "local-autodiscovery".to_owned(),
                available: true,
            });
        }
    }

    // 2. Cloud BYOK & subscription providers (all 20+ surfaced; `available: true` when key or OAuth login exists)
    for spec in CLOUD_PROVIDER_CATALOG {
        let has_byok = configured_env.contains_key(spec.env_key);
        let has_sub = subscriptions.iter().any(|p| p == spec.provider_id);
        let source = if has_sub {
            "pi-subscription".to_owned()
        } else {
            format!("byok:{}", spec.env_key)
        };
        models.push(ModelInfoWire {
            id: spec.default_model_id.to_owned(),
            provider: spec.provider_id.to_owned(),
            display_name: spec.default_model_name.to_owned(),
            source,
            available: has_byok || has_sub,
        });
    }

    Ok(models)
}
