//! Transparent per-model token pricing estimates for providers that do not
//! report USD cost directly. Unknown models return `None` — never `$0.00`.

#[derive(Debug, Clone, Copy)]
pub struct ModelPricing {
    /// USD per 1,000,000 input tokens.
    pub input_per_million: f64,
    /// USD per 1,000,000 output tokens.
    pub output_per_million: f64,
    /// USD per 1,000,000 cache-read tokens.
    pub cache_read_per_million: f64,
    /// USD per 1,000,000 cache-creation tokens.
    pub cache_creation_per_million: f64,
}

/// Look up list pricing for a known model name (normalized substring match).
/// Returns `None` when pricing is unknown so callers surface "Unknown" rather
/// than silently formatting `$0.00`.
pub fn lookup_pricing(model: &str) -> Option<ModelPricing> {
    let lower = model.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "unknown" {
        return None;
    }

    // Anthropic Claude models
    if lower.contains("claude-opus-4") || lower.contains("claude-4-opus") {
        return Some(ModelPricing {
            input_per_million: 15.0,
            output_per_million: 75.0,
            cache_read_per_million: 1.50,
            cache_creation_per_million: 18.75,
        });
    }
    if lower.contains("claude-sonnet-4")
        || lower.contains("claude-4-sonnet")
        || lower.contains("claude-3-7-sonnet")
        || lower.contains("claude-3.7-sonnet")
        || lower.contains("claude-3-5-sonnet")
        || lower.contains("claude-3.5-sonnet")
    {
        return Some(ModelPricing {
            input_per_million: 3.0,
            output_per_million: 15.0,
            cache_read_per_million: 0.30,
            cache_creation_per_million: 3.75,
        });
    }
    if lower.contains("claude-haiku-4")
        || lower.contains("claude-4-haiku")
        || lower.contains("claude-3-5-haiku")
        || lower.contains("claude-3.5-haiku")
    {
        return Some(ModelPricing {
            input_per_million: 0.80,
            output_per_million: 4.0,
            cache_read_per_million: 0.08,
            cache_creation_per_million: 1.0,
        });
    }

    // Google Gemini models
    if lower.contains("gemini-2.5-pro") || lower.contains("gemini-2-5-pro") {
        return Some(ModelPricing {
            input_per_million: 1.25,
            output_per_million: 10.0,
            cache_read_per_million: 0.31,
            cache_creation_per_million: 1.25,
        });
    }
    if lower.contains("gemini-2.5-flash") || lower.contains("gemini-2-5-flash") {
        return Some(ModelPricing {
            input_per_million: 0.15,
            output_per_million: 0.60,
            cache_read_per_million: 0.0375,
            cache_creation_per_million: 0.15,
        });
    }
    if lower.contains("gemini-2.0-flash") || lower.contains("gemini-2-0-flash") {
        return Some(ModelPricing {
            input_per_million: 0.10,
            output_per_million: 0.40,
            cache_read_per_million: 0.025,
            cache_creation_per_million: 0.10,
        });
    }
    if lower.contains("gemini-3") && lower.contains("pro") {
        return Some(ModelPricing {
            input_per_million: 2.0,
            output_per_million: 12.0,
            cache_read_per_million: 0.50,
            cache_creation_per_million: 2.0,
        });
    }
    if lower.contains("gemini-3") && lower.contains("flash") {
        return Some(ModelPricing {
            input_per_million: 0.30,
            output_per_million: 1.20,
            cache_read_per_million: 0.075,
            cache_creation_per_million: 0.30,
        });
    }

    // OpenAI / Codex models
    if lower.contains("gpt-5") || lower.contains("codex") {
        return Some(ModelPricing {
            input_per_million: 1.25,
            output_per_million: 10.0,
            cache_read_per_million: 0.125,
            cache_creation_per_million: 1.25,
        });
    }
    if lower.contains("o3") && !lower.contains("mini") {
        return Some(ModelPricing {
            input_per_million: 2.0,
            output_per_million: 8.0,
            cache_read_per_million: 0.50,
            cache_creation_per_million: 2.0,
        });
    }
    if lower.contains("o4-mini") || lower.contains("o3-mini") {
        return Some(ModelPricing {
            input_per_million: 1.10,
            output_per_million: 4.40,
            cache_read_per_million: 0.275,
            cache_creation_per_million: 1.10,
        });
    }
    if lower.contains("gpt-4.1") && !lower.contains("mini") && !lower.contains("nano") {
        return Some(ModelPricing {
            input_per_million: 2.0,
            output_per_million: 8.0,
            cache_read_per_million: 0.50,
            cache_creation_per_million: 2.0,
        });
    }
    if lower.contains("gpt-4.1-mini") || lower.contains("gpt-4o-mini") {
        return Some(ModelPricing {
            input_per_million: 0.40,
            output_per_million: 1.60,
            cache_read_per_million: 0.10,
            cache_creation_per_million: 0.40,
        });
    }
    if lower.contains("gpt-4o") {
        return Some(ModelPricing {
            input_per_million: 2.50,
            output_per_million: 10.0,
            cache_read_per_million: 1.25,
            cache_creation_per_million: 2.50,
        });
    }

    None
}

pub fn estimate_cost_usd(
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_creation_tokens: u64,
) -> Option<f64> {
    let pricing = lookup_pricing(model)?;
    let per_m = 1_000_000.0;
    let cost = (input_tokens as f64 / per_m) * pricing.input_per_million
        + (output_tokens as f64 / per_m) * pricing.output_per_million
        + (cache_read_tokens as f64 / per_m) * pricing.cache_read_per_million
        + (cache_creation_tokens as f64 / per_m) * pricing.cache_creation_per_million;
    Some(cost)
}
