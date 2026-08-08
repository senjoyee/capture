//! Azure / Foundry chat refine (`PRODUCT.md` §7.4.3).
//!
//! Behind `cloud-stt`: the same feature that gates cloud transcription. Reuses
//! [`crate::stt::wire::agent`] — do not construct a second `ureq::Agent` here.
//!
//! **One attempt, no [`crate::stt::wire::with_retry`].** Deterministic text is already a
//! valid fallback; retrying would double the worst-case latency the deadline exists to bound.

use crate::stt::models::{
    AZURE_ENDPOINT, AZURE_FOUNDRY_OPENAI_V1, AZURE_KEY_ENV, AzureChatDeployment, ChatRoute,
    ParamStyle, default_chat_deployment,
};
use crate::stt::wire;
use crate::stt::{self};

use super::refine::{
    REFINE_DEADLINE, RefineError, RefineRequest, TextRefiner, system_prompt, user_message,
};

/// Chat completions against the configured Azure chat deployment.
#[derive(Debug, Clone)]
pub struct AzureRefiner {
    api_key: String,
    deployment: AzureChatDeployment,
    agent: ureq::Agent,
}

impl AzureRefiner {
    /// Read `AZURE_API_KEY` and use [`default_chat_deployment`].
    pub fn from_env() -> Result<Self, RefineError> {
        Self::from_env_with_deployment(default_chat_deployment())
    }

    pub fn from_env_with_deployment(deployment: AzureChatDeployment) -> Result<Self, RefineError> {
        let api_key = stt::key_from_env(AZURE_KEY_ENV).map_err(|_| RefineError::MissingKey)?;
        Ok(Self {
            api_key,
            deployment,
            agent: wire::agent(REFINE_DEADLINE),
        })
    }

    #[must_use]
    pub fn deployment(&self) -> AzureChatDeployment {
        self.deployment
    }

    fn url(&self) -> String {
        match self.deployment.route {
            ChatRoute::FoundryV1 => {
                format!("{}chat/completions", AZURE_FOUNDRY_OPENAI_V1)
            }
            ChatRoute::DeploymentsChat => format!(
                "{}/openai/deployments/{}/chat/completions?api-version={}",
                AZURE_ENDPOINT.trim_end_matches('/'),
                self.deployment.name,
                self.deployment.api_version
            ),
        }
    }

    fn body(&self, req: &RefineRequest<'_>) -> Result<String, RefineError> {
        let mut root = serde_json::json!({
            "messages": [
                {"role": "system", "content": system_prompt()},
                {"role": "user", "content": user_message(req)},
            ],
        });

        // Foundry v1 puts the deployment in the body; classic Azure puts it in the path.
        if self.deployment.route == ChatRoute::FoundryV1 {
            root["model"] = serde_json::json!(self.deployment.name);
        }

        match self.deployment.params {
            ParamStyle::Classic => {
                root["max_tokens"] = serde_json::json!(1024);
                root["temperature"] = serde_json::json!(0.0);
            }
            ParamStyle::Reasoning => {
                root["max_completion_tokens"] = serde_json::json!(1024);
            }
        }

        serde_json::to_string(&root).map_err(|e| RefineError::Decode(e.to_string()))
    }
}

impl TextRefiner for AzureRefiner {
    fn name(&self) -> &str {
        self.deployment.name
    }

    fn refine(&self, req: &RefineRequest<'_>) -> Result<String, RefineError> {
        let body = self.body(req)?;
        let mut request = self.agent.post(self.url()).header("Content-Type", "application/json");

        // Foundry's OpenAI-compatible client uses Bearer; Cognitive Services chat uses api-key.
        request = match self.deployment.route {
            ChatRoute::FoundryV1 => request.header("Authorization", &format!("Bearer {}", self.api_key)),
            ChatRoute::DeploymentsChat => request.header("api-key", &self.api_key),
        };

        let response = request.send(body.as_bytes());

        let mut response = match response {
            Ok(r) => r,
            Err(ureq::Error::StatusCode(status)) => {
                return Err(RefineError::Provider {
                    status,
                    message: "request rejected".into(),
                });
            }
            Err(e) => return Err(RefineError::Network(e.to_string())),
        };

        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| RefineError::Decode(e.to_string()))?;

        if !(200..300).contains(&status) {
            return Err(RefineError::Provider {
                status,
                message: wire::provider_message(&text),
            });
        }

        parse_chat_content(&text)
    }
}

fn parse_chat_content(body: &str) -> Result<String, RefineError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| RefineError::Decode(e.to_string()))?;

    let content = value
        .pointer("/choices/0/message/content")
        .ok_or_else(|| RefineError::Decode("response contained no choices[0].message.content".into()))?;

    let text = match content {
        serde_json::Value::String(s) => s.clone(),
        other => other
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| RefineError::Decode("message content was not a string".into()))?,
    };

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(RefineError::Empty);
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stt::models::{LatencyClass, AZURE_CHAT_API_VERSION};
    use crate::transform::refine::{RefineSignals, Tone};

    fn foundry_refiner() -> AzureRefiner {
        AzureRefiner {
            api_key: "not-a-real-key".into(),
            deployment: AzureChatDeployment {
                name: "DeepSeek-V4-Flash",
                label: "DeepSeek V4 Flash",
                api_version: AZURE_CHAT_API_VERSION,
                params: ParamStyle::Classic,
                class: LatencyClass::Fast,
                route: ChatRoute::FoundryV1,
            },
            agent: wire::agent(REFINE_DEADLINE),
        }
    }

    fn classic_refiner() -> AzureRefiner {
        AzureRefiner {
            api_key: "not-a-real-key".into(),
            deployment: AzureChatDeployment {
                name: "example-chat",
                label: "Example",
                api_version: AZURE_CHAT_API_VERSION,
                params: ParamStyle::Reasoning,
                class: LatencyClass::Balanced,
                route: ChatRoute::DeploymentsChat,
            },
            agent: wire::agent(REFINE_DEADLINE),
        }
    }

    #[test]
    fn foundry_v1_url_uses_the_openai_v1_chat_completions_path() {
        assert_eq!(
            foundry_refiner().url(),
            "https://ai-joyeesen-5297.services.ai.azure.com/openai/v1/chat/completions"
        );
    }

    #[test]
    fn deployments_chat_url_puts_the_name_in_the_path() {
        let url = classic_refiner().url();
        assert!(url.contains("/openai/deployments/example-chat/chat/completions?api-version="));
        assert!(url.starts_with("https://ai-joyeesen-5297.cognitiveservices.azure.com/"));
    }

    #[test]
    fn foundry_body_includes_model_and_classic_params() {
        let body = foundry_refiner()
            .body(&RefineRequest {
                text: "hello um there",
                app: "notepad.exe",
                window_title: None,
                tone: Tone::Default,
                signals: RefineSignals { filler: true, ..RefineSignals::default() },
            })
            .unwrap();
        assert!(body.contains("\"model\":\"DeepSeek-V4-Flash\""));
        assert!(body.contains("\"max_tokens\":1024"));
        assert!(body.contains("\"temperature\":0.0"));
        assert!(!body.contains("max_completion_tokens"));
        assert!(body.contains("hello um there"));
    }

    #[test]
    fn reasoning_body_uses_max_completion_tokens_without_temperature() {
        let body = classic_refiner()
            .body(&RefineRequest {
                text: "hello",
                app: "",
                window_title: None,
                tone: Tone::Default,
                signals: RefineSignals::default(),
            })
            .unwrap();
        assert!(body.contains("\"max_completion_tokens\":1024"));
        assert!(!body.contains("\"temperature\""));
        assert!(!body.contains("\"model\""));
    }

    #[test]
    fn chat_content_is_read_from_choices() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"  Hello.  "}}]}"#;
        assert_eq!(parse_chat_content(body).unwrap(), "Hello.");
    }

    #[test]
    fn empty_chat_content_is_an_error() {
        let body = r#"{"choices":[{"message":{"content":"   "}}]}"#;
        assert!(matches!(parse_chat_content(body), Err(RefineError::Empty)));
    }
}
