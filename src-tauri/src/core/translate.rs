use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomTranslateKind {
    #[default]
    None,
    OpenAiCompatible,
    Deepl,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TranslateConfig {
    pub free_chain_enabled: bool,
    pub custom_kind: CustomTranslateKind,
    pub custom_endpoint: String,
    pub has_custom_key: bool,
}

impl TranslateConfig {
    pub fn default_keyless() -> Self {
        Self {
            free_chain_enabled: true,
            custom_kind: CustomTranslateKind::None,
            custom_endpoint: String::new(),
            has_custom_key: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct TranslateRequest {
    pub text: String,
    pub source_lang: Option<String>,
    pub target_lang: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct TranslateResponse {
    pub text: String,
    pub provider: String,
    pub cached: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_uses_keyless_chain() {
        let cfg = TranslateConfig::default_keyless();
        assert!(cfg.free_chain_enabled);
        assert_eq!(cfg.custom_kind, CustomTranslateKind::None);
        assert!(!cfg.has_custom_key);
    }
}
