//! What each Claude model accepts, read from its id.
//!
//! Ids are parsed into a family and version (`claude-opus-5-5`,
//! `claude-haiku-4-5-20251001`, `claude-3-7-sonnet-20250219`,
//! `anthropic.claude-sonnet-5-5`, `claude-opus-4-5@20251101`). Unknown or newer
//! ids get the newest, strictest rules, so a model that dropped a field never
//! receives it.

use crate::provider::{ProviderCapabilities, ThinkingSupport};

/// How [`ThinkingConfig::Off`](crate::ThinkingConfig::Off) is sent to a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ThinkingOff {
    /// Omit `thinking`: the model thinks only when asked.
    Omit,
    /// Omit `thinking`, but the model always thinks: nothing turns it off
    /// (Opus 5.5 and newer, Sonnet 5.6, Fable, Mythos).
    Never,
    /// `{"type": "disabled"}`: omitting the field would run adaptive thinking.
    Disabled,
    /// `{"type": "between_tools"}`: Sonnet 5.5's lowest setting (`disabled` is a 400).
    BetweenTools,
}

/// The `output_config.effort` levels a model takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EffortLevels {
    /// The field itself is a 400 (Sonnet / Haiku 4.5 and older).
    None,
    /// `low`, `medium`, `high` (Opus 4.5).
    UpToHigh,
    /// All but `xhigh` (Opus / Sonnet 4.6).
    WithoutXhigh,
    /// `low`, `medium`, `high`, `xhigh`, `max`.
    All,
}

impl EffortLevels {
    /// The nearest level the model takes; `None` leaves the field out.
    pub(super) fn fit(self, level: &str) -> Option<&str> {
        match (self, level) {
            (Self::None, _) => None,
            // OpenAI's lowest reasoning level.
            (_, "minimal") => Some("low"),
            (Self::UpToHigh, "xhigh" | "max") | (Self::WithoutXhigh, "xhigh") => Some("high"),
            (_, level) => Some(level),
        }
    }
}

/// What one Claude model accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ModelRules {
    /// Capabilities the request is fitted to.
    pub(super) capabilities: ProviderCapabilities,
    /// The wire form of thinking-off.
    pub(super) thinking_off: ThinkingOff,
    /// The effort levels it takes.
    pub(super) effort: EffortLevels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Opus,
    Sonnet,
    Haiku,
    Fable,
    Mythos,
}

/// `(major, minor)`.
type Version = (u32, u32);

/// Output cap of every Claude model from the 4.6 generation on.
const LARGE_OUTPUT: Option<u32> = Some(128_000);

const fn rules(
    forced_tool_choice: bool,
    thinking: ThinkingSupport,
    sampling_params: bool,
    max_output_tokens: Option<u32>,
    thinking_off: ThinkingOff,
    effort: EffortLevels,
) -> ModelRules {
    ModelRules {
        capabilities: ProviderCapabilities {
            forced_tool_choice,
            thinking,
            sampling_params,
            prompt_cache: true,
            vision: true,
            max_output_tokens,
        },
        thinking_off,
        effort,
    }
}

/// Claude 4.5 and older (Haiku 4.5 included): budget thinking, sampling, forced
/// tools; no thinking unless asked.
const LEGACY: ModelRules = rules(
    true,
    ThinkingSupport::Budget,
    true,
    None,
    ThinkingOff::Omit,
    EffortLevels::None,
);
/// Opus 4.5: as [`LEGACY`], plus the first effort levels.
const OPUS_4_5: ModelRules = ModelRules {
    effort: EffortLevels::UpToHigh,
    ..LEGACY
};
/// Opus / Sonnet 4.6: adaptive thinking, sampling still accepted.
const ADAPTIVE_WITH_SAMPLING: ModelRules = rules(
    true,
    ThinkingSupport::Adaptive,
    true,
    LARGE_OUTPUT,
    ThinkingOff::Omit,
    EffortLevels::WithoutXhigh,
);
/// Opus 4.7 / 4.8: sampling parameters removed; no thinking unless asked.
const ADAPTIVE: ModelRules = rules(
    true,
    ThinkingSupport::Adaptive,
    false,
    LARGE_OUTPUT,
    ThinkingOff::Omit,
    EffortLevels::All,
);
/// Opus 5, Sonnet 5, Haiku 5.5: adaptive thinking runs unless `disabled`.
const THINKING_BY_DEFAULT: ModelRules = rules(
    true,
    ThinkingSupport::Adaptive,
    false,
    LARGE_OUTPUT,
    ThinkingOff::Disabled,
    EffortLevels::All,
);
/// Sonnet 5.5: no forced tool choice; `between_tools` is its thinking-off.
const SONNET_5_5: ModelRules = rules(
    false,
    ThinkingSupport::Adaptive,
    false,
    LARGE_OUTPUT,
    ThinkingOff::BetweenTools,
    EffortLevels::All,
);
/// Fable 5 / Mythos 5: thinking always on, forced tool choice still accepted.
const ALWAYS_THINKING: ModelRules = rules(
    true,
    ThinkingSupport::Adaptive,
    false,
    LARGE_OUTPUT,
    ThinkingOff::Never,
    EffortLevels::All,
);
/// Opus 5.5, Fable / Mythos 5.1, and anything newer or unknown: thinking
/// always on, no forced tool choice, no sampling.
const NEWEST: ModelRules = rules(
    false,
    ThinkingSupport::Adaptive,
    false,
    LARGE_OUTPUT,
    ThinkingOff::Never,
    EffortLevels::All,
);

fn parse_family(token: &str) -> Option<Family> {
    match token {
        "opus" => Some(Family::Opus),
        "sonnet" => Some(Family::Sonnet),
        "haiku" => Some(Family::Haiku),
        "fable" => Some(Family::Fable),
        "mythos" => Some(Family::Mythos),
        _ => None,
    }
}

/// A one- or two-digit version number (`20251001` is a date, not a version).
fn version_part(token: &str) -> Option<u32> {
    if token.len() > 2 {
        return None;
    }
    token.parse().ok()
}

/// The family and version in a model id, if it names one.
fn parse(model: &str) -> Option<(Family, Version)> {
    let (_, rest) = model.split_once("claude-")?;
    // Vertex pins dated snapshots as `claude-opus-4-5@20251101`.
    let rest = rest.split('@').next().unwrap_or(rest);
    let family = rest.split('-').find_map(parse_family)?;
    let mut numbers = rest.split('-').filter_map(version_part);
    let major = numbers.next()?;
    Some((family, (major, numbers.next().unwrap_or(0))))
}

/// The rules for `model`.
pub(super) fn rules_for(model: &str) -> ModelRules {
    let Some((family, version)) = parse(model) else {
        return NEWEST;
    };
    match family {
        Family::Opus => match version {
            (4, 5) => OPUS_4_5,
            v if v < (4, 6) => LEGACY,
            v if v < (4, 7) => ADAPTIVE_WITH_SAMPLING,
            v if v < (5, 0) => ADAPTIVE,
            v if v < (5, 5) => THINKING_BY_DEFAULT,
            _ => NEWEST,
        },
        Family::Sonnet => match version {
            v if v < (4, 6) => LEGACY,
            v if v < (5, 0) => ADAPTIVE_WITH_SAMPLING,
            v if v < (5, 5) => THINKING_BY_DEFAULT,
            (5, 5) => SONNET_5_5,
            _ => NEWEST,
        },
        Family::Haiku => match version {
            v if v < (5, 0) => LEGACY,
            v if v <= (5, 5) => THINKING_BY_DEFAULT,
            _ => NEWEST,
        },
        Family::Fable | Family::Mythos => match version {
            v if v < (5, 1) => ALWAYS_THINKING,
            _ => NEWEST,
        },
    }
}

/// Whether `model` can think without being asked, and so bill output tokens it
/// never shows. `is_off`: the request turns thinking off (as far as the model
/// allows) instead of leaving `thinking` out.
#[must_use]
pub fn thinks_unasked(model: &str, is_off: bool) -> bool {
    match rules_for(model).thinking_off {
        ThinkingOff::Omit => false,
        ThinkingOff::Disabled => !is_off,
        // `between_tools` still thinks between tool calls.
        ThinkingOff::BetweenTools | ThinkingOff::Never => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_parse_into_family_and_version() {
        let cases = [
            ("claude-opus-5-5", Some((Family::Opus, (5, 5)))),
            ("claude-haiku-4-5-20251001", Some((Family::Haiku, (4, 5)))),
            ("claude-sonnet-4-20250514", Some((Family::Sonnet, (4, 0)))),
            ("claude-3-7-sonnet-20250219", Some((Family::Sonnet, (3, 7)))),
            (
                "anthropic.claude-sonnet-5-5",
                Some((Family::Sonnet, (5, 5))),
            ),
            (
                "us.anthropic.claude-opus-5-5-v1:0",
                Some((Family::Opus, (5, 5))),
            ),
            ("claude-opus-4-5@20251101", Some((Family::Opus, (4, 5)))),
            ("claude-fable-5-1", Some((Family::Fable, (5, 1)))),
            ("claude-opus-5", Some((Family::Opus, (5, 0)))),
            ("gpt-4o", None),
            ("claude-unknown-9", None),
        ];
        for (model, expected) in cases {
            assert_eq!(parse(model), expected, "{model}");
        }
    }

    #[test]
    fn each_generation_gets_its_rules() {
        let cases = [
            ("claude-haiku-4-5-20251001", LEGACY),
            ("claude-sonnet-4-5", LEGACY),
            ("claude-3-7-sonnet-20250219", LEGACY),
            ("claude-opus-4-1-20250805", LEGACY),
            ("claude-opus-4-5-20251101", OPUS_4_5),
            ("claude-opus-4-6", ADAPTIVE_WITH_SAMPLING),
            ("claude-sonnet-4-6", ADAPTIVE_WITH_SAMPLING),
            ("claude-opus-4-8", ADAPTIVE),
            ("claude-opus-5", THINKING_BY_DEFAULT),
            ("claude-sonnet-5", THINKING_BY_DEFAULT),
            ("claude-haiku-5-5", THINKING_BY_DEFAULT),
            ("claude-sonnet-5-5", SONNET_5_5),
            ("claude-opus-5-5", NEWEST),
            ("claude-opus-5-6", NEWEST),
            ("claude-sonnet-5-6", NEWEST),
            ("claude-fable-5", ALWAYS_THINKING),
            ("claude-fable-5-1", NEWEST),
            ("claude-mythos-5-1", NEWEST),
            ("claude-sonnet-7", NEWEST),
            ("not-a-claude-id", NEWEST),
        ];
        for (model, expected) in cases {
            assert_eq!(rules_for(model), expected, "{model}");
        }
    }

    #[test]
    fn newer_models_think_unasked_and_the_newest_cannot_stop() {
        // (model, `thinking` left out, thinking turned off)
        let cases = [
            ("claude-haiku-4-5", false, false),
            ("claude-opus-4-8", false, false),
            ("claude-haiku-5-5", true, false),
            ("claude-sonnet-5", true, false),
            ("claude-sonnet-5-5", true, true),
            ("claude-sonnet-5-6", true, true),
            ("claude-opus-5-6", true, true),
            ("claude-fable-5", true, true),
        ];
        for (model, omitted, off) in cases {
            assert_eq!(thinks_unasked(model, false), omitted, "{model}");
            assert_eq!(thinks_unasked(model, true), off, "{model}");
        }
    }
}
